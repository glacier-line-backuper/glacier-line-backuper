// A made-up backup from choosing a source to searching in it, played in every element with `data-backup-animation`.
// What is shown is worked out from the time alone, so that it can be paused and dragged.
(function () {
  'use strict';
  // The chat is read in between: what belongs to that counts its time from here.
  var CHAT_AT = 10;
  var FIND_AT = 37;
  var END = 44;
  // When the parts begin, what they are called, and what they say: Chinese, English.
  var PARTS = [
    [0, ['選擇來源', 'Choose a source'], ['直接讀取已安裝的 LINE：Windows、macOS，或接上電腦的 Android。手機匯出的 .txt 也能匯入。', 'It reads the LINE that is installed: on Windows, macOS, or an Android device connected to the computer. A .txt export from a phone can be imported, too.']],
    [4.5, ['決定讀哪些聊天', 'Decide which chats'], ['有未讀訊息的聊天預設不打開，以免被標成已讀；沒有新訊息的也不用再開。', 'Chats with unread messages are left closed, so that they are not marked as read. Those with nothing new need not be opened again.']],
    [10, ['從最新的讀起', 'Start with the newest'], ['打開聊天，把畫面上的訊息一則一則存進備份。只讀取，不會傳送任何東西。', 'It opens the chat and saves what is on the screen, message by message. It only reads and never sends anything.']],
    [14, ['往上捲到更早', 'Scroll up to older ones'], ['照片和檔案一起存。LINE 已經拿不出原圖時，還能留下畫面上的小圖。能存下什麼依平台與設定而定。', 'Photos and files are saved too. Where LINE no longer has the original, the small picture on the screen can still be kept. What can be saved depends on the platform and settings.']],
    [24, ['讀到開頭', 'Reach the beginning'], ['整段聊天都在了。如果中途停下，會標明讀到哪一天，下次接著讀。', 'The whole chat is there. If it stops halfway, it says how far it got and goes on from there next time.']],
    [27, ['訊息被收回', 'A message is unsent'], ['收回之前已經備份到的訊息會留著，並清楚標示。', 'What was backed up before it was unsent stays, and is clearly marked.']],
    [31.5, ['之後只補新的', 'Later, only what is new'], ['有新訊息時只讀新的部分，並核對和上次接得上。', 'When there are new messages, it reads only those and checks that they join on to the last time.']],
    [37, ['隨時找得到', 'Find it any time'], ['不用打開 LINE，直接在備份裡搜尋，再跳到那一天。', 'Search the backup without opening LINE, and jump to that day.']]
  ];
  var CHATS = [
    [['週末爬山團', 'Weekend hikers'], ['有新訊息', 'Something new'], 'yes'],
    [['家人', 'Family'], ['3 則未讀，不打開', '3 unread, left closed'], 'no'],
    [['讀書會', 'Book club'], ['沒有新訊息，略過', 'Nothing new, skipped'], 'no'],
    [['小敏', 'Mina'], ['有新訊息', 'Something new'], 'yes']
  ];
  var SOURCES = [['這台電腦上的 LINE', 'LINE on this computer'], ['接上電腦的 Android', 'An Android device'], ['手機匯出的 .txt', 'A .txt export']];
  var DONE = 16;
  var UNSENT = 18.5;
  var NEW = 22.5;
  var MIN = ['小敏', 'Mina'];
  var ZHE = ['阿哲', 'Jay'];
  var ME = null;
  // Oldest first: who, time, Chinese, English, and what it is beside text.
  var CHAT = [
    { day: ['3 月 5 日', 'March 5'] },
    { who: MIN, at: '20:14', say: ['週六要不要去爬山？', 'Hike on Saturday?'] },
    { who: ZHE, at: '20:15', say: ['好啊，走哪一條？', 'Sure, which trail?'] },
    { who: ME, at: '20:17', say: ['走湖邊那條，比較好走', 'The one by the lake, it is easier'] },
    { who: ZHE, at: '20:18', photo: true, small: true },
    { who: MIN, at: '20:20', file: ['路線圖.pdf', 'trail-map.pdf'] },
    { who: ZHE, at: '20:21', say: ['收到，我帶午餐', 'Got it, I will bring lunch'] },
    { day: ['3 月 7 日', 'March 7'] },
    { who: ME, at: '07:02', say: ['我到車站了', 'I am at the station'] },
    { who: ZHE, at: '07:05', say: ['再五分鐘！', 'Five more minutes!'] },
    { who: MIN, at: '11:38', photo: true },
    { who: MIN, at: '11:39', say: ['終於登頂', 'Made it to the top'] },
    { who: ME, at: '11:40', say: ['太美了', 'So beautiful'] },
    { who: ZHE, at: '18:22', say: ['其實我半路差點放棄', 'I almost gave up halfway'], unsent: true },
    { who: MIN, at: '18:30', say: ['下次再約', 'Let us do it again'] },
    { who: MIN, at: '21:05', say: ['照片整理好再傳給大家', 'I will send the other photos soon'], fresh: true }
  ];

  var CSS = '\
.bka{--a:#38bdf8;--l:#1e2b44;--m:#94a3b8;max-width:1000px;margin:0 auto;text-align:left;font-size:14px;line-height:1.5;color:#e6edf7}\
.bka *{box-sizing:border-box;min-width:0}\
.bka .stage{position:relative;display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:56px}\
.bka .win{border:1px solid var(--l);border-radius:14px;overflow:hidden;background:#111b2e;display:flex;flex-direction:column;height:430px}\
.bka .bar{display:flex;align-items:center;justify-content:space-between;gap:10px;padding:11px 16px;border-bottom:1px solid var(--l);font-weight:600}\
.bka .bar small{font-weight:400;font-size:13px;color:var(--m)}\
.bka .view{position:relative;flex:1;overflow:hidden}\
.bka .chat{background:#22324a}\
.bka .roll{position:absolute;left:0;right:0;top:0;padding:10px 14px;will-change:transform}\
.bka .day{text-align:center;font-size:13px;color:#b6c4d8;padding:8px 0}\
.bka .msg{display:flex;flex-direction:column;align-items:flex-start;padding:5px 0}\
.bka .msg.me{align-items:flex-end}\
.bka .who{font-size:13px;color:#b6c4d8}\
.bka .bub{max-width:82%;padding:7px 12px;border-radius:14px;background:#f1f5fb;color:#101a2b;box-shadow:0 0 0 0 var(--a)}\
.bka .me .bub{background:#a9e0c0}\
.bka .bub.read{box-shadow:0 0 0 2px var(--a)}\
.bka .bub.gone{background:none;color:#b6c4d8;border:1px dashed #5b6f8e}\
.bka .bub.pic{padding:0;overflow:hidden;width:168px;height:112px}\
.bka svg{display:block;width:100%;height:100%}\
.bka .nums{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));padding:12px 16px 10px;gap:8px}\
.bka .nums b{display:block;font-size:26px;line-height:1.1;font-variant-numeric:tabular-nums}\
.bka .nums span{font-size:13px;color:var(--m)}\
.bka .track{height:4px;margin:0 16px 8px;border-radius:2px;background:var(--l);overflow:hidden}\
.bka .track i{display:block;height:100%;background:var(--a);transform-origin:left}\
.bka .rows{position:absolute;left:0;right:0;bottom:0;padding:0 16px 10px}\
.bka .row{display:grid;grid-template-columns:44px 52px minmax(0,1fr);gap:8px;overflow:hidden;white-space:nowrap}\
.bka .row>*{overflow:hidden;text-overflow:ellipsis;padding:3px 0}\
.bka .row time{color:var(--m);font-variant-numeric:tabular-nums}\
.bka .row em{font-style:normal;color:#fbbf24;border:1px solid rgba(251,191,36,.5);border-radius:99px;padding:0 7px;font-size:13px;margin-right:6px}\
.bka .row .kept{color:var(--a)}\
.bka .fly{position:absolute;left:0;top:0;width:12px;height:12px;margin:-6px;border-radius:50%;background:var(--a);opacity:0;pointer-events:none}\
.bka .say{min-height:6.6em;max-width:640px;margin:20px auto 0;text-align:center;color:#b6c4d8;font-size:16px;line-height:1.6}\
.bka .say b{display:block;color:#e6edf7;font-size:20px}\
.bka .pic{position:relative}.bka .pic.small svg{filter:blur(2px);opacity:.55}\
.bka .pic label{position:absolute;left:0;right:0;bottom:0;padding:4px;text-align:center;font-size:13px;background:#0b1422;color:#e6edf7}\
.bka .over{position:absolute;inset:0;background:#070c16;display:grid;place-items:center;visibility:hidden}\
.bka .over .win{width:100%;max-width:620px;height:auto;max-height:100%}\
.bka .list{display:grid;gap:10px;padding:16px}\
.bka .pick{display:grid;grid-template-columns:22px minmax(0,1fr) auto;gap:12px;align-items:center;padding:13px 14px;border-radius:10px;background:#0d1524;border:1px solid var(--l);font-size:16px}\
.bka .pick i{width:22px;height:22px;border-radius:6px;border:2px solid #5b6f8e}\
.bka .pick.on{border-color:var(--a)}.bka .pick.on i{border-color:var(--a);background:var(--a)}\
.bka .pick.off{opacity:.6}.bka .pick small{font-size:13px;color:var(--m);text-align:right}\
.bka .field{margin:16px 16px 0;padding:11px 14px;border-radius:10px;border:1px solid var(--a);background:#0d1524;font-size:17px;min-height:48px}\
.bka .hit{padding:13px 14px;border-radius:10px;background:#0d1524;border:1px solid var(--l)}\
.bka .hit small{display:block;color:var(--m);font-size:13px}.bka mark{background:#fbbf24;color:#101a2b;border-radius:3px;padding:0 2px}\
.bka .parts{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:8px;margin-top:18px}\
.bka .parts button{width:auto;height:auto;min-height:44px;border-radius:10px;padding:9px 12px;background:#111b2e;border:1px solid var(--l);color:#b6c4d8;font:inherit;font-size:14px;text-align:left}\
.bka .parts button.on{border-color:var(--a);color:#fff}\
.bka .ctl{display:flex;align-items:center;gap:14px;max-width:560px;margin:0 auto}\
.bka button{flex:none;width:44px;height:44px;border-radius:50%;border:0;background:var(--a);color:#04121c;cursor:pointer;padding:13px}\
.bka input{flex:1;height:44px;margin:0;accent-color:var(--a);cursor:pointer;background:none}\
.bka button:focus-visible,.bka input:focus-visible{outline:2px solid #fff;outline-offset:2px}\
.bka .note{margin:14px 0 0;text-align:center;font-size:13px;color:var(--m)}\
@media(max-width:700px){.bka .stage{grid-template-columns:minmax(0,1fr);gap:22px}.bka .win{height:280px}.bka .parts{grid-template-columns:repeat(2,minmax(0,1fr))}.bka .say{min-height:9.6em}.bka .pick{font-size:15px;grid-template-columns:22px minmax(0,1fr)}.bka .pick small{grid-column:2;text-align:left}}';

  var HILL = '<svg viewBox="0 0 168 112" aria-hidden="true"><defs><linearGradient id="bka-sky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#5aa7dd"/><stop offset="1" stop-color="#fbd9a8"/></linearGradient></defs><path fill="url(#bka-sky)" d="M0 0h168v112H0z"/><circle cx="126" cy="44" r="11" fill="#fff3cf"/><path fill="#8fb0cc" d="M0 76c22-10 34-26 52-30 16 4 30 24 50 26 22 0 42-16 66-14v54H0z"/><path fill="#48718f" d="M0 92c20-4 40-30 62-44 20 14 38 38 58 42 18 2 34-8 48-8v30H0z"/><path fill="#36576f" d="M62 48c20 14 38 38 58 42l-8 22H74c4-22-2-42-12-64z"/><path fill="#1f3a4b" d="M0 104c40-12 110-12 168-2v10H0z"/></svg>';
  var PLAY = '<svg viewBox="0 0 18 18" aria-hidden="true"><path fill="currentColor" d="M4 1.5v15l12-7.5z"/></svg>';
  var PAUSE = '<svg viewBox="0 0 18 18" aria-hidden="true"><path fill="currentColor" d="M3 1.5h4v15H3zM11 1.5h4v15h-4z"/></svg>';

  function both(words) { return '<span lang="zh-Hant">' + words[0] + '</span><span lang="en">' + words[1] + '</span>'; }
  function clamp(x) { return Math.max(0, Math.min(1, x)); }
  function ease(x) { x = clamp(x); return x * x * (3 - 2 * x); }

  function start(box) {
    var messages = CHAT.filter(function (one) { return !one.day; });
    function inside(one) {
      if (one.small) return HILL + '<label>' + both(['照片已過期', 'Photo expired']) + '</label>';
      if (one.photo) return HILL;
      if (one.file) return both(one.file);
      return both(one.say);
    }
    function kept(one) {
      if (one.small) return '<span class="kept">' + both(['小圖：路線.jpg', 'Small picture: trail.jpg']) + '</span>';
      if (one.photo) return '<span class="kept">media/' + both(['登頂.jpg', 'summit.jpg']) + '</span>';
      if (one.file) return '<span class="kept">media/' + both(one.file) + '</span>';
      return (one.unsent ? '<em hidden>' + both(['已收回', 'Unsent']) + '</em>' : '') + both(one.say);
    }
    box.classList.add('bka');
    box.innerHTML = '<div class="stage" aria-hidden="true"><div class="win"><div class="bar">' + both(['週末爬山團', 'Weekend hikers']) + '<small>' +
      both(['你的 LINE', 'Your LINE']) + '</small></div><div class="view chat"><div class="roll">' + CHAT.map(function (one) {
        if (one.day) return '<div class="day">' + both(one.day) + '</div>';
        return '<div class="msg' + (one.who ? '' : ' me') + '">' + (one.who ? '<span class="who">' + both(one.who) + '</span>' : '') +
          '<div class="bub' + (one.photo ? ' pic' : '') + (one.small ? ' small' : '') + '">' + inside(one) + '</div></div>';
      }).join('') + '</div></div></div><div class="win"><div class="bar">' + both(['你的備份', 'Your backup']) + '<small class="state"></small></div><div class="nums">' +
      [['則訊息', 'messages'], ['張照片', 'photos'], ['個檔案', 'files']].map(function (one) { return '<div><b>0</b><span>' + both(one) + '</span></div>'; }).join('') +
      '</div><div class="track"><i></i></div><div class="view"><div class="rows">' + messages.map(function (one) {
        return '<div class="row"><time>' + one.at + '</time><span>' + both(one.who || ['我', 'Me']) + '</span><span>' + kept(one) + '</span></div>';
      }).join('') + '</div></div></div><i class="fly"></i>' +
      '<div class="over from"><div class="win"><div class="bar">' + both(['備份來源', 'Backup source']) + '</div><div class="list">' + SOURCES.map(function (one) {
        return '<div class="pick"><i></i><span>' + both(one) + '</span></div>';
      }).join('') + '</div></div></div><div class="over which"><div class="win"><div class="bar">' + both(['聊天', 'Chats']) + '</div><div class="list">' + CHATS.map(function (one) {
        return '<div class="pick"><i></i><span>' + both(one[0]) + '</span><small>' + both(one[1]) + '</small></div>';
      }).join('') + '</div></div></div><div class="over find"><div class="win"><div class="bar">' + both(['搜尋備份', 'Search the backup']) + '</div><div class="field"></div><div class="list"><div class="hit"><small>' +
      both(['週末爬山團・3 月 5 日 20:17・我', 'Weekend hikers · March 5, 20:17 · Me']) + '</small>' + both(['走<mark>湖邊</mark>那條，比較好走', 'The one by the <mark>lake</mark>, it is easier']) + '</div></div></div></div></div><p class="say"></p><div class="ctl"><button type="button"></button>' +
      '<input type="range" min="0" max="' + END + '" step="0.05" value="0"></div><div class="parts">' + PARTS.map(function (one) { return '<button type="button">' + both(one[1]) + '</button>'; }).join('') + '</div><p class="note">' + both(['聊天內容都是虛構的，實際速度依聊天長短而定。', 'The chat is made up. Real speed depends on how long a chat is.']) + '</p>';

    function one(selector) { return box.querySelector(selector); }
    function all(selector) { return Array.prototype.slice.call(box.querySelectorAll(selector)); }
    var stage = one('.stage'), view = one('.chat'), roll = one('.roll'), fly = one('.fly'), say = one('.say'), state = one('.state');
    var bubbles = all('.bub'), lines = all('.msg'), rows = all('.row'), nums = all('.nums b'), bar = one('.track i'), button = one('.ctl button'), parts = all('.parts button'), from = one('.from'), which = one('.which'), find = one('.find'), sources = all('.from .pick'), chats = all('.which .pick'), field = one('.field'), hit = one('.hit'), slide = one('input');
    var unsent = messages.findIndex(function (m) { return m.unsent; }), fresh = messages.length - 1;
    var was = bubbles[unsent].innerHTML;
    var gone = both(['已收回訊息', 'Message unsent']);
    var now = 0, playing = false, last = 0, seen = false, said = null, label = '';
    var low = 0, high = 0, room = 0, reads = [];

    // How far it is scrolled, from the top of the chat.
    function scrolled(t) {
      var up = low - low * ease((t - 3) / 10.5);
      var down = low * ease((t - 16.6) / 1.4);
      var more = (high - low) * ease((t - NEW) / 0.4);
      return (t < 15 ? up : down) + more;
    }
    function measure() {
      bubbles[unsent].innerHTML = was;
      bubbles[unsent].classList.remove('gone');
      lines[fresh].style.display = '';
      room = view.clientHeight;
      high = Math.max(0, roll.offsetHeight - room);
      low = Math.max(0, high - lines[fresh].offsetHeight);
      // Each is read from the newest up, once it is in view.
      reads = [];
      var next = 1.2;
      for (var at = fresh - 1; at >= 0; at--) {
        while (next < DONE - 2 && lines[at].offsetTop + 6 < scrolled(next)) next += 0.05;
        reads[at] = next;
        next += 0.5;
      }
      reads[fresh] = NEW + 1.2;
    }

    function draw() {
      var t = Math.max(0, Math.min(now, FIND_AT) - CHAT_AT), top = scrolled(t), count = 0, photos = 0, files = 0, flying = -1;
      roll.style.transform = 'translate3d(0,' + -top + 'px,0)';
      lines[fresh].style.visibility = t >= NEW ? 'visible' : 'hidden';
      messages.forEach(function (message, at) {
        var since = t - reads[at], grown = ease((since - 0.35) / 0.25);
        if (since >= 0.45) { count++; photos += message.photo ? 1 : 0; files += message.file ? 1 : 0; }
        if (since >= 0 && since < 0.5) flying = at;
        bubbles[at].classList.toggle('read', since >= 0 && since < 0.7);
        rows[at].style.height = 27 * grown + 'px';
        rows[at].style.opacity = grown;
      });
      var out = t >= UNSENT;
      if (bubbles[unsent].classList.contains('gone') !== out) {
        bubbles[unsent].classList.toggle('gone', out);
        bubbles[unsent].innerHTML = out ? gone : was;
      }
      rows[unsent].querySelector('em').hidden = t < UNSENT + 0.8;
      [count, photos, files].forEach(function (value, at) { nums[at].textContent = value; });
      bar.style.transform = 'scaleX(' + (t >= DONE - 2 ? 1 : count / fresh) + ')';
      if (flying >= 0) {
        var f = ease((t - reads[flying]) / 0.45), home = stage.getBoundingClientRect(), spot = bubbles[flying].getBoundingClientRect(), to = rows[flying].getBoundingClientRect();
        var x0 = spot.left + spot.width / 2 - home.left, y0 = spot.top + spot.height / 2 - home.top, x1 = to.left + 20 - home.left, y1 = to.top + 12 - home.top;
        fly.style.transform = 'translate3d(' + (x0 + (x1 - x0) * f) + 'px,' + (y0 + (y1 - y0) * f - 30 * Math.sin(Math.PI * f)) + 'px,0)';
        fly.style.opacity = f < 1 ? 1 : 0;
      } else fly.style.opacity = 0;
      over(from, now < 4.5);
      over(which, now >= 4.5 && now < CHAT_AT);
      over(find, now >= FIND_AT);
      sources.forEach(function (line, at) { line.classList.toggle('on', at === 0 && now > 1.5); });
      chats.forEach(function (line, at) {
        var told = now > 5.3 + at * 0.7;
        line.classList.toggle('on', told && CHATS[at][2] === 'yes');
        line.classList.toggle('off', told && CHATS[at][2] === 'no');
        line.querySelector('small').style.opacity = told ? 1 : 0;
      });
      var en = document.documentElement.dataset.lang === 'en', word = en ? 'lake' : '湖邊';
      field.textContent = word.slice(0, Math.floor(clamp((now - FIND_AT - 0.8) / 1.2) * word.length + 0.001)) || '\u00a0';
      hit.style.opacity = now > FIND_AT + 2.3 ? 1 : 0;
      var part = PARTS.filter(function (one) { return now >= one[0]; }).pop();
      if (said !== part) {
        said = part;
        say.innerHTML = '<b>' + both(part[1]) + '</b>' + both(part[2]);
        parts.forEach(function (one, at) { one.classList.toggle('on', PARTS[at] === part); one.setAttribute('aria-current', PARTS[at] === part ? 'step' : 'false'); });
      }
      var text = t < 1 ? ['準備中', 'Getting ready'] : t < DONE - 2 || (t >= NEW && t < reads[fresh] + 0.5) ? ['備份中', 'Backing up'] : ['已是最新', 'Up to date'];
      if (label !== text[0]) { label = text[0]; state.innerHTML = both(text); }
      slide.value = now;
      slide.setAttribute('aria-valuetext', part[1][en ? 1 : 0]);
    }
    function over(panel, on) { panel.style.visibility = on ? 'visible' : 'hidden'; }
    function play(on) {
      playing = on;
      last = 0;
      button.innerHTML = on ? PAUSE : PLAY;
      var en = document.documentElement.dataset.lang === 'en';
      button.setAttribute('aria-label', on ? (en ? 'Pause' : '暫停') : (en ? 'Play' : '播放'));
      slide.setAttribute('aria-label', en ? 'Position in the animation' : '動畫進度');
      if (on) requestAnimationFrame(step);
    }
    function step(at) {
      if (!playing) return;
      if (last && seen) now = (now + Math.min(0.1, (at - last) / 1000)) % END;
      last = at;
      if (seen) draw();
      requestAnimationFrame(step);
    }
    function again() { measure(); draw(); }

    button.addEventListener('click', function () { play(!playing); });
    slide.addEventListener('input', function () { now = Math.min(END - 0.01, Number(slide.value)); play(false); draw(); });
    parts.forEach(function (one, at) { one.addEventListener('click', function () { now = PARTS[at][0]; draw(); play(true); }); });
    new ResizeObserver(again).observe(view);
    new MutationObserver(function () { again(); play(playing); }).observe(document.documentElement, { attributes: true, attributeFilter: ['data-lang'] });
    new IntersectionObserver(function (entries) { seen = entries[entries.length - 1].isIntersecting; }, { threshold: 0.2 }).observe(box);
    measure();
    // Who asked for less motion sees it finished, and plays it if they like.
    var still = matchMedia('(prefers-reduced-motion: reduce)').matches;
    if (still) now = END - 0.01;
    draw();
    play(!still);
  }

  var style = document.createElement('style');
  style.textContent = CSS;
  document.head.appendChild(style);
  document.querySelectorAll('[data-backup-animation]').forEach(start);
})();
