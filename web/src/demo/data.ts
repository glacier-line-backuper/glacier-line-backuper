/**
 * Made-up chats for the demo build. Nothing here is a real person, group or conversation, and
 * the pictures are drawn by this file.
 */
import {
  ChatCoverage,
  ChatInfo,
  CollectorConfig,
  Keepsakes,
  MessageRecord,
  MessageType,
  Reading,
  ReadingMethod,
  RemoteChatEntry,
  Sender,
} from '../api';

/** The made-up owner of the backup, in each language. */
export const SELF_NAMES = { 'zh-TW': '小安', en: 'Alex', ja: '悠', th: 'ปอนด์' } as const;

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
    `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="420" viewBox="0 0 640 420">` +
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
    `<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200" viewBox="0 0 200 200">` +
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
  coverage?: ChatCoverage;
  info: ChatInfo;
  messages: MessageRecord[];
  keepsakes?: Keepsakes;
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

export type DemoLocale = 'zh-TW' | 'en' | 'ja' | 'th';

type ChatSpec = [id: string, title: string, isGroup: boolean, lines: Line[]];

/** The same six made-up chats, told in each language of the interface. */
function specs(locale: DemoLocale): ChatSpec[] {
  const ME = SELF_NAMES[locale];
  switch (locale) {
    case 'en':
      return [
        ['family', 'Family', true, [
          [6, '08:12', 'Mom', 'Good morning, lovely weather today'],
          [6, '08:15', 'Dad', null, { sticker: 0 }],
          [6, '12:40', 'Emma', 'This is my lunch', { photo: 4 }],
          [6, '12:43', ME, 'Looks great, where is that?'],
          [6, '12:45', 'Emma', 'New place next to the office, I will take you all next time'],
          [3, '19:02', 'Mom', 'Are you coming home for lunch this Sunday? I need to shop first'],
          [3, '19:10', ME, 'Yes, I should be there around noon'],
          [3, '19:11', 'Emma', 'Me too, but a bit later'],
          [3, '19:20', 'Dad', 'Then I will order the cake, it is Grandma\'s birthday'],
          [3, '19:21', 'Mom', null, { sticker: 1 }],
          [1, '10:05', 'Dad', 'Sorted the photos from the mountain trip', { photo: 0 }],
          [1, '10:05', 'Dad', null, { photo: 3 }],
          [1, '10:06', 'Dad', null, { photo: 2 }],
          [1, '10:20', ME, 'The sunrise one is really good'],
          [1, '10:22', 'Mom', 'Let\'s all go again next time'],
          [0, '09:30', 'Emma', 'I will bring fruit on Sunday'],
          [0, '09:31', ME, 'OK, I will bring drinks'],
        ]],
        ['reunion', 'College reunion', true, [
          [9, '21:00', 'Jack', 'Everyone, let\'s plan the ten-year reunion'],
          [9, '21:04', 'Sophie', 'Yes! Which month?'],
          [9, '21:10', 'Ben', 'Any time after March works for me'],
          [9, '21:15', ME, 'Same here, I am freer after March'],
          [8, '13:22', 'Jack', 'I made a form, please fill in the dates you can make https://example.com/reunion-form'],
          [8, '13:40', 'Sophie', 'Done'],
          [8, '18:05', 'Ben', 'I have a shortlist of restaurants https://example.com/restaurant-list'],
          [5, '20:11', 'Jack', 'Results are in: Saturday evening, March 14 suits most of us'],
          [5, '20:12', 'Jack', 'reunion-plan.pdf', { file: 'reunion-plan.pdf' }],
          [5, '20:30', ME, 'Got it, I will be there'],
          [5, '20:31', 'Sophie', null, { sticker: 0 }],
          [2, '11:48', 'Ben', 'Found the photos from our graduation trip', { photo: 1 }],
          [2, '11:50', 'Sophie', 'Wow, that takes me back'],
          [2, '11:52', ME, 'We all looked so young'],
        ]],
        ['wen', 'Sophie', false, [
          [4, '18:30', 'Sophie', 'Are you off work yet?'],
          [4, '18:42', ME, 'Just left the office, what\'s up'],
          [4, '18:43', 'Sophie', 'What was the book you recommended last time?'],
          [4, '18:45', ME, 'The Night Lighthouse. I can lend it to you'],
          [4, '18:46', 'Sophie', 'Perfect, give it to me on Saturday?', { replyTo: 'The Night Lighthouse. I can lend it to you' }],
          [4, '18:47', ME, 'No problem'],
          [2, '22:10', 'Sophie', 'Meet at the station at 2 pm on Saturday', { unsent: true }],
          [2, '22:12', 'Sophie', 'Wrong chat, haha'],
          [0, '12:15', 'Sophie', 'Finished the book, it was really good'],
          [0, '12:18', ME, 'I have the sequel too, want it?'],
          [0, '12:19', 'Sophie', 'Yes!'],
        ]],
        ['project', 'Project team', true, [
          [7, '09:05', 'Kevin', 'Morning, weekly meeting at 3 pm today'],
          [7, '09:06', 'Amy', 'Got it'],
          [7, '14:55', 'Kevin', 'Meeting link https://example.com/meeting/weekly'],
          [7, '16:20', 'Amy', 'Meeting notes are ready', { file: 'weekly-notes.pdf' }],
          [4, '10:12', ME, 'Second version of the design is up', { photo: 5 }],
          [4, '10:30', 'Kevin', 'Better colors than the last one, the button could be a bit bigger'],
          [4, '10:34', ME, 'OK, I will change it this afternoon'],
          [1, '17:48', 'Amy', 'Staging is updated https://example.com/staging'],
          [1, '17:55', 'Kevin', 'Thanks, we review it tomorrow'],
          [0, '08:58', 'Kevin', 'If the review goes well we launch on Friday'],
        ]],
        ['landlord', 'Mr. Chen (landlord)', false, [
          [12, '20:00', 'Mr. Chen', 'Hello, rent is due at the start of next month as usual'],
          [12, '20:05', ME, 'OK, thank you'],
          [3, '15:30', ME, 'Hello Mr. Chen, the bathroom tap is leaking a little'],
          [3, '15:42', 'Mr. Chen', 'OK, I will send a plumber on Thursday afternoon'],
          [3, '15:43', ME, 'I am home on Thursday afternoon, thank you'],
          [2, '16:10', 'Mr. Chen', 'The plumber says it is fixed, let me know if anything else comes up'],
        ]],
        ['gym', 'Kai', false, [
          [5, '06:40', 'Kai', 'Leg day today, see you at the gym at seven'],
          [5, '06:42', ME, 'I will be ten minutes late'],
          [5, '06:43', 'Kai', null, { sticker: 2 }],
          [1, '21:15', 'Kai', 'Ran twenty kilometers this week', { photo: 3 }],
          [1, '21:20', ME, 'Impressive, I only did eight'],
        ]],
      ];
    case 'ja':
      return [
        ['family', '家族グループ', true, [
          [6, '08:12', 'お母さん', 'おはよう、今日はいい天気ね'],
          [6, '08:15', 'お父さん', null, { sticker: 0 }],
          [6, '12:40', '美咲', 'お昼はこれ', { photo: 4 }],
          [6, '12:43', ME, 'おいしそう、どこのお店？'],
          [6, '12:45', '美咲', '会社の隣に新しくできたお店。今度みんなで行こう'],
          [3, '19:02', 'お母さん', '今週の日曜日、ごはん食べに帰ってくる？先に買い物したいの'],
          [3, '19:10', ME, '行くよ、お昼ごろ着くと思う'],
          [3, '19:11', '美咲', '私も行く、少し遅くなるけど'],
          [3, '19:20', 'お父さん', 'じゃあケーキを予約しておくよ、おばあちゃんの誕生日だから'],
          [3, '19:21', 'お母さん', null, { sticker: 1 }],
          [1, '10:05', 'お父さん', 'この前の山旅行の写真を整理したよ', { photo: 0 }],
          [1, '10:05', 'お父さん', null, { photo: 3 }],
          [1, '10:06', 'お父さん', null, { photo: 2 }],
          [1, '10:20', ME, '日の出の写真、すごくいいね'],
          [1, '10:22', 'お母さん', 'また家族みんなで行きましょう'],
          [0, '09:30', '美咲', '日曜日は果物を持っていくね'],
          [0, '09:31', ME, 'じゃあ飲み物を持っていくよ'],
        ]],
        ['reunion', '大学同窓会', true, [
          [9, '21:00', '健太', 'みんな、卒業十周年の同窓会を企画しよう'],
          [9, '21:04', '彩', 'いいね！何月にする？'],
          [9, '21:10', '大輔', '3月以降ならいつでも大丈夫'],
          [9, '21:15', ME, '私も3月以降のほうが都合がいい'],
          [8, '13:22', '健太', 'フォームを作ったので、参加できる日を入力してください https://example.com/reunion-form'],
          [8, '13:40', '彩', '入力したよ'],
          [8, '18:05', '大輔', 'お店の候補リストがあるよ https://example.com/restaurant-list'],
          [5, '20:11', '健太', '結果が出ました。3月14日（土）の夜が一番多いです'],
          [5, '20:12', '健太', '同窓会の予定.pdf', { file: '同窓会の予定.pdf' }],
          [5, '20:30', ME, '了解、参加します'],
          [5, '20:31', '彩', null, { sticker: 0 }],
          [2, '11:48', '大輔', '卒業旅行の写真が出てきた', { photo: 1 }],
          [2, '11:50', '彩', 'わあ、懐かしい'],
          [2, '11:52', ME, 'あの頃はみんな若かったね'],
        ]],
        ['wen', '彩', false, [
          [4, '18:30', '彩', '仕事終わった？'],
          [4, '18:42', ME, '今会社を出たところ、どうしたの'],
          [4, '18:43', '彩', 'この前おすすめしてくれた本、なんていう名前だっけ'],
          [4, '18:45', ME, '『夜の灯台』だよ。貸してあげる'],
          [4, '18:46', '彩', 'やった、土曜日に持ってきてくれる？', { replyTo: '『夜の灯台』だよ。貸してあげる' }],
          [4, '18:47', ME, 'もちろん'],
          [2, '22:10', '彩', '土曜日の午後2時に駅で集合', { unsent: true }],
          [2, '22:12', '彩', '送るグループを間違えた（笑）'],
          [0, '12:15', '彩', '本、読み終わったよ。すごく面白かった'],
          [0, '12:18', ME, '続編もあるけど、読む？'],
          [0, '12:19', '彩', '読む！'],
        ]],
        ['project', 'プロジェクト連絡', true, [
          [7, '09:05', 'Kevin', 'おはようございます。今日の午後3時から週次ミーティングです'],
          [7, '09:06', 'Amy', '了解です'],
          [7, '14:55', 'Kevin', '会議リンク https://example.com/meeting/weekly'],
          [7, '16:20', 'Amy', '議事録をまとめました', { file: '週次議事録.pdf' }],
          [4, '10:12', ME, 'デザイン第2版をアップしました', { photo: 5 }],
          [4, '10:30', 'Kevin', '前より配色がいいですね。ボタンはもう少し大きくてもいいかも'],
          [4, '10:34', ME, 'はい、午後に直します'],
          [1, '17:48', 'Amy', 'テスト環境を更新しました https://example.com/staging'],
          [1, '17:55', 'Kevin', 'お疲れさまです。明日確認します'],
          [0, '08:58', 'Kevin', '今日の確認が順調なら金曜日にリリースです'],
        ]],
        ['landlord', '大家 佐藤さん', false, [
          [12, '20:00', '佐藤さん', 'こんにちは。来月の家賃もいつも通り月初にお振込みください'],
          [12, '20:05', ME, '承知しました。ありがとうございます'],
          [3, '15:30', ME, '佐藤さん、こんにちは。浴室の蛇口から少し水が漏れています'],
          [3, '15:42', '佐藤さん', 'わかりました。木曜日の午後に業者を向かわせます'],
          [3, '15:43', ME, '木曜日の午後は家にいます。ありがとうございます'],
          [2, '16:10', '佐藤さん', '修理が終わったそうです。また何かあれば連絡ください'],
        ]],
        ['gym', '翔', false, [
          [5, '06:40', '翔', '今日は脚の日。7時にジムで'],
          [5, '06:42', ME, '10分遅れる'],
          [5, '06:43', '翔', null, { sticker: 2 }],
          [1, '21:15', '翔', '今週は20キロ走った', { photo: 3 }],
          [1, '21:20', ME, 'すごい、こっちは8キロだけ'],
        ]],
      ];
    case 'th':
      return [
        ['family', 'กลุ่มครอบครัว', true, [
          [6, '08:12', 'แม่', 'อรุณสวัสดิ์ วันนี้อากาศดีมาก'],
          [6, '08:15', 'พ่อ', null, { sticker: 0 }],
          [6, '12:40', 'น้องมิ้นท์', 'มื้อเที่ยงวันนี้', { photo: 4 }],
          [6, '12:43', ME, 'น่ากินจัง ร้านอยู่ที่ไหน'],
          [6, '12:45', 'น้องมิ้นท์', 'ร้านเปิดใหม่ข้างออฟฟิศ คราวหน้าพาทุกคนไปนะ'],
          [3, '19:02', 'แม่', 'วันอาทิตย์นี้กลับมากินข้าวที่บ้านไหม แม่จะได้ไปซื้อของก่อน'],
          [3, '19:10', ME, 'กลับครับ น่าจะถึงตอนเที่ยง'],
          [3, '19:11', 'น้องมิ้นท์', 'หนูก็กลับ แต่จะช้าหน่อย'],
          [3, '19:20', 'พ่อ', 'งั้นพ่อไปสั่งเค้กนะ วันเกิดคุณย่า'],
          [3, '19:21', 'แม่', null, { sticker: 1 }],
          [1, '10:05', 'พ่อ', 'จัดรูปตอนไปเที่ยวดอยเสร็จแล้ว', { photo: 0 }],
          [1, '10:05', 'พ่อ', null, { photo: 3 }],
          [1, '10:06', 'พ่อ', null, { photo: 2 }],
          [1, '10:20', ME, 'รูปพระอาทิตย์ขึ้นสวยมาก'],
          [1, '10:22', 'แม่', 'คราวหน้าไปกันทั้งบ้านอีกนะ'],
          [0, '09:30', 'น้องมิ้นท์', 'วันอาทิตย์หนูจะเอาผลไม้ไป'],
          [0, '09:31', ME, 'โอเค งั้นผมเอาเครื่องดื่มไป'],
        ]],
        ['reunion', 'เลี้ยงรุ่นมหาวิทยาลัย', true, [
          [9, '21:00', 'ต้น', 'ทุกคน มานัดเลี้ยงรุ่นครบรอบสิบปีกันเถอะ'],
          [9, '21:04', 'ฝน', 'ดีเลย! เดือนไหนดี'],
          [9, '21:10', 'บอส', 'หลังเดือนมีนาคมได้หมด'],
          [9, '21:15', ME, 'เราก็ว่างหลังเดือนมีนาคมเหมือนกัน'],
          [8, '13:22', 'ต้น', 'ทำฟอร์มไว้แล้ว ช่วยกรอกวันที่สะดวกหน่อย https://example.com/reunion-form'],
          [8, '13:40', 'ฝน', 'กรอกแล้ว'],
          [8, '18:05', 'บอส', 'มีรายชื่อร้านอาหารที่อยากแนะนำ https://example.com/restaurant-list'],
          [5, '20:11', 'ต้น', 'ผลออกแล้ว คืนวันเสาร์ที่ 14 มีนาคม คนว่างเยอะที่สุด'],
          [5, '20:12', 'ต้น', 'กำหนดการเลี้ยงรุ่น.pdf', { file: 'กำหนดการเลี้ยงรุ่น.pdf' }],
          [5, '20:30', ME, 'รับทราบ ไปแน่นอน'],
          [5, '20:31', 'ฝน', null, { sticker: 0 }],
          [2, '11:48', 'บอส', 'เจอรูปตอนไปเที่ยวหลังเรียนจบ', { photo: 1 }],
          [2, '11:50', 'ฝน', 'โห คิดถึงจัง'],
          [2, '11:52', ME, 'ตอนนั้นทุกคนยังเด็กกันอยู่เลย'],
        ]],
        ['wen', 'ฝน', false, [
          [4, '18:30', 'ฝน', 'เลิกงานหรือยัง'],
          [4, '18:42', ME, 'เพิ่งออกจากออฟฟิศ มีอะไรเหรอ'],
          [4, '18:43', 'ฝน', 'หนังสือที่แนะนำคราวก่อนชื่ออะไรนะ'],
          [4, '18:45', ME, '“ประภาคารยามค่ำ” เดี๋ยวให้ยืมได้'],
          [4, '18:46', 'ฝน', 'เยี่ยมเลย วันเสาร์เอามาให้ได้ไหม', { replyTo: '“ประภาคารยามค่ำ” เดี๋ยวให้ยืมได้' }],
          [4, '18:47', ME, 'ได้เลย'],
          [2, '22:10', 'ฝน', 'วันเสาร์บ่ายสองเจอกันที่สถานี', { unsent: true }],
          [2, '22:12', 'ฝน', 'ส่งผิดกลุ่ม ฮ่าๆ'],
          [0, '12:15', 'ฝน', 'อ่านหนังสือจบแล้ว สนุกมาก'],
          [0, '12:18', ME, 'มีภาคต่อด้วยนะ เอาไหม'],
          [0, '12:19', 'ฝน', 'เอา!'],
        ]],
        ['project', 'คุยงานโปรเจกต์', true, [
          [7, '09:05', 'Kevin', 'สวัสดีตอนเช้า วันนี้บ่ายสามประชุมประจำสัปดาห์'],
          [7, '09:06', 'Amy', 'รับทราบ'],
          [7, '14:55', 'Kevin', 'ลิงก์ประชุม https://example.com/meeting/weekly'],
          [7, '16:20', 'Amy', 'สรุปการประชุมเรียบร้อยแล้ว', { file: 'สรุปประชุมประจำสัปดาห์.pdf' }],
          [4, '10:12', ME, 'อัปโหลดดีไซน์เวอร์ชันสองแล้ว', { photo: 5 }],
          [4, '10:30', 'Kevin', 'สีดีกว่าเวอร์ชันก่อน ปุ่มน่าจะใหญ่ขึ้นอีกหน่อย'],
          [4, '10:34', ME, 'ได้ เดี๋ยวบ่ายนี้แก้'],
          [1, '17:48', 'Amy', 'อัปเดตระบบทดสอบแล้ว https://example.com/staging'],
          [1, '17:55', 'Kevin', 'ขอบคุณมาก พรุ่งนี้ตรวจรับงาน'],
          [0, '08:58', 'Kevin', 'ถ้าวันนี้ตรวจผ่าน วันศุกร์ขึ้นระบบจริง'],
        ]],
        ['landlord', 'คุณสมชาย (เจ้าของห้อง)', false, [
          [12, '20:00', 'คุณสมชาย', 'สวัสดีครับ ค่าเช่าเดือนหน้าโอนต้นเดือนเหมือนเดิมได้เลย'],
          [12, '20:05', ME, 'ได้ครับ ขอบคุณครับ'],
          [3, '15:30', ME, 'สวัสดีครับคุณสมชาย ก๊อกน้ำในห้องน้ำรั่วนิดหน่อย'],
          [3, '15:42', 'คุณสมชาย', 'ได้ครับ จะให้ช่างเข้าไปดูบ่ายวันพฤหัส'],
          [3, '15:43', ME, 'บ่ายวันพฤหัสผมอยู่ห้องครับ ขอบคุณครับ'],
          [2, '16:10', 'คุณสมชาย', 'ช่างบอกว่าซ่อมเสร็จแล้ว มีอะไรแจ้งได้อีกนะครับ'],
        ]],
        ['gym', 'ก้อง', false, [
          [5, '06:40', 'ก้อง', 'วันนี้เล่นขา เจอกันที่ยิมเจ็ดโมง'],
          [5, '06:42', ME, 'ไปช้าสิบนาทีนะ'],
          [5, '06:43', 'ก้อง', null, { sticker: 2 }],
          [1, '21:15', 'ก้อง', 'อาทิตย์นี้วิ่งไปยี่สิบกิโล', { photo: 3 }],
          [1, '21:20', ME, 'สุดยอด เราได้แค่แปดกิโล'],
        ]],
      ];
    default:
      return [
        ['family', '家族群組', true, [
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
        ]],
        ['reunion', '大學同學會', true, [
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
        ]],
        ['wen', '小雯', false, [
          [4, '18:30', '小雯', '你下班了嗎？'],
          [4, '18:42', ME, '剛出公司，怎麼了'],
          [4, '18:43', '小雯', '想問你上次推薦的那本書叫什麼'],
          [4, '18:45', ME, '《夜裡的燈塔》，我可以借你'],
          [4, '18:46', '小雯', '太好了，週六拿給我？', { replyTo: '《夜裡的燈塔》，我可以借你' }],
          [4, '18:47', ME, '沒問題'],
          [2, '22:10', '小雯', '週六下午兩點在車站集合', { unsent: true }],
          [2, '22:12', '小雯', '傳錯群組了哈哈'],
          [0, '12:15', '小雯', '書看完了，真的很好看'],
          [0, '12:18', ME, '我還有續集，要嗎'],
          [0, '12:19', '小雯', '要！'],
        ]],
        ['project', '專案討論', true, [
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
        ]],
        ['landlord', '房東 陳先生', false, [
          [12, '20:00', '陳先生', '您好，下個月租金一樣月初匯款即可'],
          [12, '20:05', ME, '好的，謝謝'],
          [3, '15:30', ME, '陳先生您好，浴室水龍頭有點漏水'],
          [3, '15:42', '陳先生', '好，我請師傅週四下午過去看'],
          [3, '15:43', ME, '週四下午我在家，謝謝'],
          [2, '16:10', '陳先生', '師傅說已經修好了，有問題再跟我說'],
        ]],
        ['gym', '阿凱', false, [
          [5, '06:40', '阿凱', '今天練腿，七點健身房見'],
          [5, '06:42', ME, '我會晚十分鐘'],
          [5, '06:43', '阿凱', null, { sticker: 2 }],
          [1, '21:15', '阿凱', '這週跑了二十公里', { photo: 3 }],
          [1, '21:20', ME, '太猛了，我才八公里'],
        ]],
      ];
  }
}

export function buildDemoChats(locale: DemoLocale = 'zh-TW'): DemoChat[] {
  demoMedia.clear();
  const chats = specs(locale).map(([id, title, isGroup, lines]) => chat(id, title, isGroup, lines));
  addSources(chats);
  addKeepsakes(chats, locale);
  return chats;
}

const KEEPSAKES: Record<DemoLocale, Record<
  'trip' | 'party' | 'plan' | 'before' | 'reply' | 'albumCard' | 'noteCard',
  string
>> = {
  'zh-TW': {
    trip: '山上兩天一夜',
    party: '阿嬤生日',
    plan: '週日 12:00 在家吃飯\n要帶：水果、飲料、蛋糕',
    before: '週日 11:30 在家吃飯\n要帶：水果、飲料',
    reply: '收到，我帶水果',
    albumCard: '[相簿]',
    noteCard: '[記事本]',
  },
  en: {
    trip: 'Two days in the mountains',
    party: 'Grandma\'s birthday',
    plan: 'Sunday lunch at home, 12:00\nTo bring: fruit, drinks, cake',
    before: 'Sunday lunch at home, 11:30\nTo bring: fruit, drinks',
    reply: 'OK, I will bring the fruit',
    albumCard: '[Albums]',
    noteCard: '[Notes]',
  },
  ja: {
    trip: '山で一泊二日',
    party: 'おばあちゃんの誕生日',
    plan: '日曜 12:00 家でお昼ごはん\n持ち物：果物、飲み物、ケーキ',
    before: '日曜 11:30 家でお昼ごはん\n持ち物：果物、飲み物',
    reply: '了解、果物を持っていくね',
    albumCard: '[アルバム]',
    noteCard: '[ノート]',
  },
  th: {
    trip: 'เที่ยวภูเขาสองวัน',
    party: 'วันเกิดคุณยาย',
    plan: 'วันอาทิตย์ 12:00 กินข้าวที่บ้าน\nของที่ต้องเอามา: ผลไม้ เครื่องดื่ม เค้ก',
    before: 'วันอาทิตย์ 11:30 กินข้าวที่บ้าน\nของที่ต้องเอามา: ผลไม้ เครื่องดื่ม',
    reply: 'โอเค เดี๋ยวเอาผลไม้ไป',
    albumCard: '[อัลบั้ม]',
    noteCard: '[โน้ต]',
  },
};

/** Two albums and a note of the family. */
function addKeepsakes(chats: DemoChat[], locale: DemoLocale) {
  const family = chats.find((c) => c.info.chat_id === 'family');
  if (!family) return;
  const text = KEEPSAKES[locale];
  const items = (folder: string, seeds: number[], goneAt?: number) =>
    seeds.map((seed, index) => {
      const path = `media/${folder}/${seed}.svg`;
      demoMedia.set(path, photo(seed));
      return {
        path,
        mime: 'image/svg+xml',
        size: 240_000 + seed * 9_137,
        sha256: `demo-${folder}-${seed}`,
        since: at(4, '03:00'),
        ...(index === goneAt ? { gone_since: at(1, '03:00') } : {}),
      };
    });
  const [first, second] = family.info.members.map((m) => m.display_name);
  // The cards LINE puts into the chat as an album or a note is made.
  const card = (id: string, sender: string, timestamp: string, said: string) => {
    const model = family.messages.find((m) => m.sender.display_name === sender && !m.media);
    if (model) family.messages.push({ ...model, id, timestamp, text: said });
  };
  card('demo_family_album', second, at(1, '10:12'), `${text.albumCard} ${text.trip}`);
  card('demo_family_note', first, at(3, '19:30'), `${text.noteCard} ${text.plan.split('\n')[0]}`);
  family.messages.sort((a, b) => a.timestamp.localeCompare(b.timestamp));
  family.messages.forEach((m, index) => (m.seq = index + 1));
  family.keepsakes = {
    albums: [
      {
        id: 'trip',
        name: text.trip,
        items: items('albums/trip', [0, 1, 2, 3, 5], 3),
        told: 4,
        whole: true,
        read_at: at(0, '03:00'),
      },
      {
        id: 'party',
        name: text.party,
        items: items('albums/party', [4, 9]),
        told: 6,
        whole: false,
        read_at: at(0, '03:00'),
      },
    ],
    notes: [
      {
        id: 'lunch',
        author: first,
        at: at(3, '19:30'),
        text: text.plan,
        earlier_texts: [text.before],
        items: items('notes/lunch', [10]),
        comments: [{ author: second, at: at(3, '19:42'), text: text.reply }],
        read_at: at(0, '03:00'),
      },
    ],
  };
}

/** One chat that three sources read, and one that was not read whole. */
function addSources(chats: DemoChat[]) {
  const reading = (method: ReadingMethod, more: Partial<Reading> = {}): Reading => ({
    source: { method, platform: 'windows' },
    read_at: at(0, '03:00'),
    ...more,
  });
  const reunion = chats.find((c) => c.info.chat_id === 'reunion');
  reunion?.messages.forEach((m, index) => {
    m.readings = [reading('txt-export'), reading('ui-tree')];
    // The export was made before the last messages came.
    if (index >= 11) m.readings.shift();
    if (index === 2 && m.text) {
      const path = 'screens/demo/0001.svg';
      demoMedia.set(path, screenOf(m.sender.display_name, m.text));
      m.readings.push(
        reading('recognition', {
          text: m.text.slice(0, -1),
          sender: { id: 'u_misread', display_name: `${m.sender.display_name}.` },
          certainty: 71,
          screens: [path],
        })
      );
    }
    if (index === 3 && m.text) {
      m.readings.push(reading('recognition', { text: m.text.slice(0, 5), cut: true }));
    }
  });
  const landlord = chats.find((c) => c.info.chat_id === 'landlord');
  if (landlord) {
    const [first, last] = [landlord.messages[1], landlord.messages[2]];
    landlord.messages.forEach((m) => (m.readings = [reading('ui-tree')]));
    landlord.messages[0].readings = [reading('ui-tree', { untold: ['sender'] })];
    landlord.messages[0].sender = { id: 'unknown', display_name: '' };
    landlord.coverage = {
      whole: false,
      read_back_to: landlord.messages[0].timestamp,
      ended: 'limit',
      gaps: [{ after: first.timestamp, before: last.timestamp }],
      gaps_elsewhere: 0,
    };
  }
}

function screenOf(sender: string, text: string): string {
  return svgUrl(
    `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="420">` +
      `<rect width="640" height="420" fill="#8cabd8"/>` +
      `<text x="40" y="150" font-size="18" fill="#1e293b">${sender}</text>` +
      `<rect x="36" y="164" rx="16" width="${Math.min(560, 40 + text.length * 26)}" height="52" fill="#fff"/>` +
      `<text x="54" y="197" font-size="22" fill="#111">${text}</text></svg>`
  );
}

/** What the LINE chat list would offer to the automatic backup. */
export function demoRemoteChats(chats: DemoChat[], config: CollectorConfig): RemoteChatEntry[] {
  const known = chats.map(({ info, messages }) => ({
    title: info.title,
    preview: messages.at(-1)?.text ?? '',
  }));
  const named = [...config.selected_chat_titles, ...config.excluded_chat_titles]
    .filter((title) => !known.some((chat) => chat.title === title))
    .map((title) => ({ title, preview: '' }));
  return [...known, ...named].map((chat) => ({
    ...chat,
    date_label: '',
    unread_count: 0,
    selected: config.select_all_chats
      ? !config.excluded_chat_titles.includes(chat.title)
      : config.selected_chat_titles.includes(chat.title),
  }));
}
