package app.glacier.linebackuper;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.GestureDescription;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Path;
import android.graphics.Rect;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.time.LocalDate;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.Executor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicLong;

/**
 * The part of the app that Android lets see the screen. It goes through LINE's list of chats,
 * opens one after another, reads it, and hands it to the app's own server. It types nothing and
 * presses nothing but a chat in the list, the tab of the list and Back; a chat with something
 * unread in it is not opened, as LINE would tell the others that it was read.
 */
public final class ReadService extends AccessibilityService implements Reader.Screen {
    private static final String LINE = "jp.naver.line.android";
    private static final int VIEW_SCROLLED = 0x1000;
    private static final int ACTION_CLICK = 16;
    private static final int GLOBAL_ACTION_BACK = 1;
    private static final int NEW_TASK = 0x10000000;
    /** FLAG_PREFETCH_DESCENDANTS_DEPTH_FIRST | FLAG_PREFETCH_UNINTERRUPTIBLE. */
    private static final int WITH_ALL_UNDER_IT = 0x8 | 0x20;

    /**
     * How the list of messages is moved and when it counts as at rest, in milliseconds: no word
     * from the screen for `QUIET`, the finger moving for `MOVE` and held still for `HOLD`. These
     * were measured on LINE: shorter, and the list is still moving when it is read.
     */
    private static final long QUIET = 60;
    private static final long MOVE = 120;
    private static final long HOLD = 80;
    /** How long LINE is waited for when it is not what the user has before them. */
    private static final long PATIENCE = 180000;

    /** The service, while Android keeps it switched on. */
    static volatile ReadService running;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Executor atOnce = new Executor() {
        @Override
        public void execute(Runnable work) {
            work.run();
        }
    };
    private volatile Cover cover;
    private volatile long lastEvent;
    private final AtomicLong scrolled = new AtomicLong();
    private volatile boolean told;
    private volatile boolean stop;
    private volatile boolean reading;
    private volatile long since;
    private volatile String chat = "";
    private volatile LocalDate back;

    /** The title of the chat that is open, asked for once. */
    private Node title;
    /** Lines read before this chat in this run, and in all since LINE was started. */
    private int linesBefore;
    /** Where the finger goes down, from left to right. */
    private double middle;
    private int held;
    private int pictures;

    /** The run ends, and why. */
    private static final class Ended extends Exception {
        Ended(String why) {
            super(why);
        }
    }

    @Override
    protected void onServiceConnected() {
        running = this;
    }

    @Override
    public boolean onUnbind(Intent intent) {
        stop = true;
        running = null;
        return false;
    }

    @Override
    public void onInterrupt() {}

    @Override
    public void onAccessibilityEvent(AccessibilityEvent event) {
        lastEvent = SystemClock.uptimeMillis();
        try {
            if (event.getEventType() == VIEW_SCROLLED) {
                // A list that tells of moving without saying how far (the older kinds of
                // list say 0) has told nothing.
                int went = event.getScrollDeltaY();
                if (went != 0) {
                    scrolled.addAndGet(went);
                    told = true;
                }
            }
        } catch (Throwable none) {
            // An event that does not tell: the rows themselves will.
        }
    }

    boolean busy() {
        return reading;
    }

    void stop() {
        stop = true;
    }

    /** Go through LINE's chats. To be called while the app is in front, which then opens LINE. */
    void start() {
        if (reading) {
            return;
        }
        reading = true;
        stop = false;
        linesBefore = 0;
        pictures = 0;
        photosLarge = 0;
        ledAway = false;
        chat = "";
        back = null;
        since = SystemClock.uptimeMillis();
        uncover();
        State.begin();
        new Thread(new Runnable() {
            @Override
            public void run() {
                boolean good = false;
                String words;
                try {
                    words = round();
                    good = true;
                } catch (Ended ended) {
                    words = ended.getMessage();
                    // (To be stopped by the user is no failure.)
                    good = stop;
                } catch (InterruptedException ended) {
                    words = Words.of("已停止。", "Stopped.");
                    good = stop;
                } catch (Throwable error) {
                    words = Words.of("出錯了：", "Something went wrong: ") + error;
                    // Where it was, and nothing of what was read.
                    for (StackTraceElement at : error.getStackTrace()) {
                        android.util.Log.w("GlacierReader", at.toString());
                    }
                }
                // (What the server took is gone already; of a chat cut off there may be pictures.)
                Copy.clear(Server.inbox(ReadService.this));
                // (Counts only.)
                android.util.Log.i("GlacierReader", "ended: " + words.replace('\n', ' '));
                State.end(good, words);
                reading = false;
                showEnd(good, words);
            }
        }, "reader").start();
    }

    // ---- From chat to chat ----

    /** What became of the chats of a run. */
    private int read;
    private int unread;
    private int unsure;
    private int notWhole;
    private int tooLong;
    private int notOpened;

    private String round() throws Exception {
        File knownFile = new File(getFilesDir(), "known.json");
        Known known = new Known(knownFile.exists() ? text(knownFile) : "{}");
        File inbox = Server.inbox(this);
        Server.of(this);
        Copy.clear(inbox);
        read = 0;
        unread = 0;
        unsure = 0;
        notWhole = 0;
        tooLong = 0;
        notOpened = 0;
        held = held();
        int most = mostLines();
        Done done = new Done();
        ChatList list = list();
        middle = list.middle();
        cover(middle);
        list = toFirst(list);
        int still = 0;
        while (still < 2 && !stop) {
            ChatList.Row next = null;
            for (ChatList.Row row : list.rows) {
                if (!list.inReach(row) || !done.isNew(list, row)) {
                    continue;
                }
                State.seen(done.count());
                if (row.unread) {
                    unread += 1;
                } else if (row.unsure) {
                    unsure += 1;
                } else if (known.unchanged(row)) {
                    State.chatDone();
                } else {
                    next = row;
                    break;
                }
            }
            if (next == null) {
                ChatList before = list;
                double high = list.bottom - list.top;
                drag(list.middle(), list.top + high * 0.8, list.top + high * 0.2);
                list = list();
                still = list.standsAs(before) ? still + 1 : 0;
                continue;
            }
            still = 0;
            if (open(list, next)) {
                chat(known, next, inbox);
                put(knownFile, known.json());
                State.chatDone();
                if (most - held < most / 10 && !stop) {
                    // The next start is taken for the answer to this.
                    hold(0);
                    throw new Ended(sum() + "\n" + full());
                }
            }
            if (!stop) {
                list = list();
            }
        }
        return (stop ? Words.of("已停止。讀到的都保留了；讀到一半的那一天，下次再讀。", "Stopped. What was read is kept; a day read in part is read again next time. ") : "") + sum();
    }

    private String sum() {
        StringBuilder all = new StringBuilder();
        all.append(Words.of("這次讀了 " + read + " 個聊天，共 " + linesBefore + " 則訊息、" + pictures + " 張圖片（其中 " + photosLarge + " 張照片是點開後的大圖）。",
                "Chats read this time: " + read + ", with " + linesBefore + " messages and " + pictures + " pictures, of which " + photosLarge + " are photos as large as LINE shows them."));
        if (unread > 0) {
            all.append(Words.of("\n" + unread + " 個聊天有未讀訊息，沒有打開。", "\nChats with unread messages, which were not opened: " + unread + "."));
        }
        if (unsure > 0) {
            all.append(Words.of("\n" + unsure + " 個聊天在清單上沒有顯示最新訊息與時間，不確定有沒有未讀，所以沒有打開。", "\nChats that show neither a latest message nor a time, so that it is not known whether they are unread, and were not opened: " + unsure + "."));
        }
        if (notWhole > 0) {
            all.append(Words.of("\n" + notWhole + " 個聊天沒有讀完整，下次會再讀。", "\nChats that could not be read as a whole and are read again next time: " + notWhole + "."));
        }
        if (tooLong > 0) {
            all.append(Words.of("\n" + tooLong + " 個聊天太長，只讀到最近的部分，更早的訊息不在備份裡。", "\nChats too long to be read to their beginning, whose older messages are not in the backup: " + tooLong + "."));
        }
        if (notOpened > 0) {
            all.append(Words.of("\n" + notOpened + " 列打開後不是聊天，略過了。", "\nRows that did not open a chat and were passed over: " + notOpened + "."));
        }
        return all.toString();
    }

    private static String full() {
        return Words.of("LINE 一次打開後能安全讀取的量已經用完。請把 LINE 從最近使用的 App 中滑掉，再按一次「立即備份」。讀完的聊天不用重讀，沒讀完的那個會從最新的訊息再讀一次。",
                "As much was read as is safe before LINE is restarted. Swipe LINE away from the recent apps and back up again. Chats read to the end are not read again; the one that was cut off is, from its newest message.");
    }

    /** The list of chats, gone back to where a chat or something else lies over it. */
    private ChatList list() throws Exception {
        long waiting = SystemClock.uptimeMillis();
        int strange = 0;
        int backs = 0;
        while (true) {
            if (stop) {
                // (Nothing more is pressed.)
                throw new Ended(Words.of("已停止。讀到的都保留了；讀到一半的那一天，下次再讀。", "Stopped. What was read is kept; a day read in part is read again next time. ") + sum());
            }
            Node screen = look(true);
            if (screen == null || screen.children.isEmpty()) {
                State.phase("waiting");
                if (SystemClock.uptimeMillis() - waiting > PATIENCE) {
                    throw new Ended(Words.of("等了三分鐘，LINE 沒有在前面。", "LINE was not in front for three minutes. ") + sum());
                }
                Thread.sleep(500);
                continue;
            }
            waiting = SystemClock.uptimeMillis();
            State.phase("reading");
            ChatList list = ChatList.of(screen, LocalDate.now());
            if (list != null && !list.rows.isEmpty()) {
                return list;
            }
            if (screen.named(Phone.MESSAGE_LIST) != null) {
                performGlobalAction(GLOBAL_ACTION_BACK);
            } else if (ChatList.hasTab(screen)) {
                if (strange % 4 == 1) {
                    press("bnb_chat");
                }
            } else if (strange > 0 && strange % 6 == 0 && backs < 3) {
                // Some page of LINE lies over the list.
                backs += 1;
                performGlobalAction(GLOBAL_ACTION_BACK);
            }
            strange += 1;
            if (strange > 40) {
                throw new Ended(Words.of("找不到 LINE 的聊天列表。請在 LINE 打開「聊天」分頁再試一次。",
                        "LINE's list of chats was not found. Open the Chats tab in LINE and try again."));
            }
            Thread.sleep(600);
        }
    }

    private ChatList toFirst(ChatList list) throws Exception {
        for (int still = 0, turn = 0; still < 2 && turn < 200; turn++) {
            ChatList before = list;
            double high = list.bottom - list.top;
            drag(list.middle(), list.top + high * 0.2, list.top + high * 0.85);
            Thread.sleep(150);
            list = list();
            still = list.standsAs(before) ? still + 1 : 0;
        }
        return list;
    }

    /** Opens a chat, if its row still stands where it was seen and nothing unread has come. */
    private boolean open(ChatList seen, ChatList.Row row) throws Exception {
        ChatList now = ChatList.of(orEmpty(look(true)), LocalDate.now());
        ChatList.Row there = null;
        for (ChatList.Row one : now == null ? new ArrayList<ChatList.Row>() : now.rows) {
            if (one.key().equals(row.key())) {
                there = one;
            }
        }
        if (there == null || there.unread || there.unsure || !now.inReach(there)) {
            notOpened += 1;
            return false;
        }
        // LINE may name its parts anew and the mark then be overlooked.
        if (drawsUnread(now, there)) {
            unread += 1;
            return false;
        }
        title = null;
        tap(now.middle(), there.y + there.height / 2.0);
        for (int tries = 0; tries < 24 && !stop; tries++) {
            Thread.sleep(250);
            Node screen = orEmpty(look());
            Node header = screen.named(Phone.CHAT_TITLE);
            if (screen.named(Phone.MESSAGE_LIST) != null && header != null && same(header.text, row.title)) {
                return true;
            }
            title = null;
        }
        notOpened += stop ? 0 : 1;
        return false;
    }

    /** Whether the picture of a row shows the mark of unread messages, on Android 14 and later. */
    private boolean drawsUnread(ChatList list, ChatList.Row row) throws InterruptedException {
        // (Before that a picture of LINE alone is not to be had, and what lies over it has colours.)
        Bitmap shown = Build.VERSION.SDK_INT >= 34 ? screen() : null;
        if (shown == null) {
            return false;
        }
        try {
            int x = (int) Math.max(0, list.x + list.width * Mark.FROM_LEFT - shownLeft);
            int y = (int) Math.max(0, row.y + row.height * Mark.FROM_TOP - shownTop);
            int across = (int) Math.min(shown.getWidth(), list.x + list.width - shownLeft) - x;
            int down = (int) Math.min(shown.getHeight(), row.y + row.height - shownTop) - y;
            if (across <= 0 || down <= 0) {
                return false;
            }
            int[] dots = new int[across * down];
            shown.getPixels(dots, 0, across, x, y, across, down);
            return Mark.in(dots, across, row.height);
        } finally {
            shown.recycle();
        }
    }

    private static boolean same(String header, String row) {
        String plain = header.replaceAll("\\s+", " ").trim();
        String wanted = row.replaceAll("\\s+", " ").trim();
        return plain.equals(wanted) || plain.replaceAll(" ?\\([\\d,.]+\\)$", "").equals(wanted);
    }

    private static Node orEmpty(Node screen) {
        return screen == null ? new Node() : screen;
    }

    private void chat(Known known, ChatList.Row row, File inbox) throws Exception {
        chat = row.title;
        photosLeft = PHOTOS_OPENED;
        photosFailed = 0;
        State.chat(row.title);
        try {
            Map<?, ?> taken = part(known, row, inbox, known.since(row) == null ? onlyFrom() : known.since(row));
            if (taken != null && Boolean.TRUE.equals(taken.get("not_met")) && !stop) {
                // Nothing of it is in the backup any more: all of it, then.
                known.forget(row);
                part(known, row, inbox, onlyFrom());
            }
            read += 1;
        } finally {
            chat = "";
            back = null;
            State.chat("");
        }
    }

    /**
     * For trying the app out without reading chats to their beginning: the file `days.txt` in its
     * folder says how many days back a chat is read at first. Null where there is none.
     */
    private LocalDate onlyFrom() {
        try {
            return LocalDate.now().minusDays(Integer.parseInt(text(new File(getFilesDir(), "days.txt")).trim()));
        } catch (Exception none) {
            return null;
        }
    }

    private Map<?, ?> part(Known known, ChatList.Row row, File inbox, LocalDate from) throws Exception {
        Reader reader = new Reader(this, LocalDate.now(), 0);
        reader.since = from;
        int most = mostLines();
        boolean fresh = held < most / 10;
        reader.mostLines = Math.max(1, most - held);
        Transcript transcript;
        try {
            transcript = reader.read();
        } catch (Reader.NoChat none) {
            notWhole += 1;
            return null;
        } catch (Reader.NotUnderstood strange) {
            throw new Ended(Words.of("看不懂 LINE 顯示的日期或時間「" + strange.words + "」。請把 LINE 的語言改成中文、日文、英文或泰文，再試一次。",
                    "LINE shows a day or a time as \"" + strange.words + "\", which is not understood. Set LINE to Chinese, Japanese, English or Thai and try again."));
        }
        int lines = transcript.lines.size();
        linesBefore += lines;
        hold(held + lines);
        State.lines(linesBefore);
        boolean whole = reader.failed == null && transcript.gaps == 0
                && (transcript.ended == Transcript.Ended.BEGINNING || transcript.ended == Transcript.Ended.SINCE);
        // (Counts and reasons only.)
        android.util.Log.i("GlacierReader", "a chat: " + lines + " lines, ended by " + transcript.ended + ", gaps " + transcript.gaps
                + (reader.failed == null ? "" : ", failed: " + reader.failed.getClass().getName()));
        // Another reading would end at the same place: what is new in the chat is read from now
        // on, and that the older part is missing is told.
        // (Not where only what was left over from other chats could be read.)
        boolean full = fresh && reader.failed == null && transcript.gaps == 0 && transcript.ended == Transcript.Ended.LINES;
        tooLong += full ? 1 : 0;
        notWhole += whole || full ? 0 : 1;
        if (lines == 0) {
            if (whole) {
                known.read(row, from);
            }
            return null;
        }
        for (Transcript.Line line : transcript.lines) {
            pictures += line.picture == null ? 0 : 1;
            photosLarge += line.picture != null && line.picture.startsWith(LARGE) ? 1 : 0;
        }
        State.phase("saving");
        String name = "chat.json";
        put(new File(inbox, name), transcript.json());
        Map<?, ?> taken = Server.of(this).take(name);
        Copy.clear(inbox);
        State.phase("reading");
        if ((whole || full) && !Boolean.TRUE.equals(taken.get("not_met"))) {
            known.read(row, transcript.lines.get(lines - 1).date);
        }
        return taken;
    }

    // ---- How much LINE can bear ----

    private int mostLines() {
        try {
            return Reader.linesFor(((android.app.ActivityManager) getSystemService("activity")).getLargeMemoryClass());
        } catch (RuntimeException none) {
            return Reader.LINES_PER_START;
        }
    }

    private File heldFile() {
        return new File(getFilesDir(), "lines-since-line-started.txt");
    }

    private int held() {
        try {
            return Integer.parseInt(text(heldFile()).trim());
        } catch (Exception none) {
            return 0;
        }
    }

    private void hold(int lines) {
        held = lines;
        try {
            put(heldFile(), Integer.toString(lines));
        } catch (Exception full) {
            // Nowhere to write: the limit of this run still holds.
        }
    }

    private static String text(File file) throws IOException {
        return new String(Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8);
    }

    /** The whole file or, if the app is ended in the middle of it, the one that was there. */
    private static void put(File file, String text) throws IOException {
        File next = new File(file.getPath() + ".new");
        FileOutputStream out = new FileOutputStream(next);
        try {
            out.write(text.getBytes(StandardCharsets.UTF_8));
        } finally {
            out.close();
        }
        if (!next.renameTo(file)) {
            throw new IOException("cannot be written: " + file.getName());
        }
    }

    // ---- What the user sees of it ----

    private final Cover.Run run = new Cover.Run() {
        @Override
        public int lines() {
            return State.lines();
        }

        @Override
        public String chat() {
            return chat;
        }

        @Override
        public String day() {
            LocalDate now = back;
            return now == null ? null : now.toString();
        }

        @Override
        public long seconds() {
            return (SystemClock.uptimeMillis() - since) / 1000;
        }

        @Override
        public boolean stopping() {
            return stop;
        }

        @Override
        public void stop() {
            stop = true;
        }
    };

    private void cover(final double middle) {
        main.post(new Runnable() {
            @Override
            public void run() {
                if (!reading || cover != null) {
                    return;
                }
                cover = new Cover(ReadService.this, middle, true, run);
                try {
                    // Before Android 14 a picture of the screen shows what lies over LINE too:
                    // there only the bar at the top does.
                    cover.show(Build.VERSION.SDK_INT >= 34);
                } catch (RuntimeException none) {
                    // The reading does not depend on it.
                    uncover();
                }
            }
        });
    }

    private void showEnd(final boolean good, final String words) {
        main.post(new Runnable() {
            @Override
            public void run() {
                if (cover == null) {
                    return;
                }
                try {
                    cover.finish(good ? Words.of("備份結束", "The backup has ended") : Words.of("備份停下來了", "The backup stopped"), good, words,
                            new android.view.View.OnClickListener() {
                                @Override
                                public void onClick(android.view.View view) {
                                    uncover();
                                    startActivity(new Intent(ReadService.this, MainActivity.class).addFlags(NEW_TASK));
                                }
                            }, new android.view.View.OnClickListener() {
                                @Override
                                public void onClick(android.view.View view) {
                                    uncover();
                                }
                            });
                } catch (RuntimeException none) {
                    uncover();
                }
            }
        });
    }

    /** Takes away what says how the last backup ended. */
    void closeEnd() {
        if (!reading) {
            uncover();
        }
    }

    private void uncover() {
        main.post(new Runnable() {
            @Override
            public void run() {
                if (cover != null) {
                    cover.remove();
                    cover = null;
                }
            }
        });
    }

    // ---- What is on screen ----

    private void settle() throws InterruptedException {
        long began = SystemClock.uptimeMillis();
        while (SystemClock.uptimeMillis() - lastEvent < QUIET && SystemClock.uptimeMillis() - began < 1500) {
            Thread.sleep(10);
        }
    }

    private AccessibilityNodeInfo root() throws InterruptedException {
        for (int tries = 0; tries < 10; tries++) {
            AccessibilityNodeInfo root = getRootInActiveWindow();
            if (root != null) {
                return root;
            }
            Thread.sleep(100);
        }
        return null;
    }

    /**
     * Android fails now and then, with an error of its own, when the screen changes while it is
     * asked about. Such a look is taken again: one with a part left out would look like a chat
     * without those messages.
     */
    private Node look(boolean all) throws InterruptedException {
        for (int tries = 1; ; tries++) {
            settle();
            // (From the third time on every part is asked for on its own.)
            together = tries < 3;
            try {
                return all ? whole() : messages();
            } catch (RuntimeException changed) {
                if (tries >= 12) {
                    throw changed;
                }
                Thread.sleep(40 * tries);
            }
        }
    }

    private boolean together = true;

    @Override
    public Node look() throws InterruptedException {
        return look(false);
    }

    /** All of LINE's screen; an empty one while another app is in front. */
    private Node whole() throws InterruptedException {
        AccessibilityNodeInfo root = root();
        if (root == null) {
            return null;
        }
        try {
            return LINE.contentEquals(String.valueOf(root.getPackageName())) ? describe(root) : new Node();
        } finally {
            root.recycle();
        }
    }

    /**
     * The list of messages and the title of the chat, once nothing has changed for a moment.
     * Every element costs a question to LINE, so the rest of the screen is not asked for.
     */
    private Node messages() throws InterruptedException {
        AccessibilityNodeInfo root = root();
        if (root == null) {
            return null;
        }
        try {
            if (!LINE.contentEquals(String.valueOf(root.getPackageName()))) {
                return new Node();
            }
            List<AccessibilityNodeInfo> lists = root.findAccessibilityNodeInfosByViewId(LINE + ":id/" + Phone.MESSAGE_LIST);
            Node screen = new Node();
            Rect bounds = new Rect();
            root.getBoundsInScreen(bounds);
            screen.width = bounds.right - bounds.left;
            screen.height = bounds.bottom - bounds.top;
            if (lists == null || lists.isEmpty()) {
                return screen;
            }
            if (title == null) {
                List<AccessibilityNodeInfo> titles = root.findAccessibilityNodeInfosByViewId(LINE + ":id/" + Phone.CHAT_TITLE);
                title = titles == null || titles.isEmpty() ? new Node() : describe(titles.get(0));
            }
            screen.children.add(title);
            screen.children.add(describe(lists.get(0)));
            return screen;
        } finally {
            root.recycle();
        }
    }

    private Node describe(AccessibilityNodeInfo from) {
        Node node = new Node();
        Rect bounds = new Rect();
        from.getBoundsInScreen(bounds);
        node.x = bounds.left;
        node.y = bounds.top;
        node.width = bounds.right - bounds.left;
        node.height = bounds.bottom - bounds.top;
        CharSequence text = from.getText();
        node.text = text == null ? "" : text.toString().replace("\r", "");
        CharSequence label = from.getContentDescription();
        node.label = label == null ? "" : label.toString();
        CharSequence cls = from.getClassName();
        node.cls = cls == null ? "" : cls.toString();
        String id = from.getViewIdResourceName();
        node.id = id == null ? "" : id.substring(id.lastIndexOf('/') + 1);
        node.selected = from.isSelected();
        int count = from.getChildCount();
        for (int at = 0; at < count; at++) {
            // From Android 13 on a child can be asked for together with all under it, in one
            // question to LINE where it took one for every element.
            AccessibilityNodeInfo child = together && Build.VERSION.SDK_INT >= 33 ? from.getChild(at, WITH_ALL_UNDER_IT) : from.getChild(at);
            if (child == null) {
                continue;
            }
            if (child.isVisibleToUser()) {
                node.children.add(describe(child));
            }
            child.recycle();
        }
        return node;
    }

    private void press(String id) throws InterruptedException {
        AccessibilityNodeInfo root = root();
        List<AccessibilityNodeInfo> found = root == null ? null : root.findAccessibilityNodeInfosByViewId(LINE + ":id/" + id);
        if (found != null && !found.isEmpty()) {
            found.get(0).performAction(ACTION_CLICK);
        }
    }

    // ---- Pictures ----

    /** So many photos of a chat are opened, and no more after so many in a row that did not come. */
    private static final int PHOTOS_OPENED = 20;
    private static final int NOT_HAD = 3;
    /** How long LINE is left alone after a photo before its list is moved: else it jumps to its end. */
    private static final long AFTER_PHOTO = 2200;

    /** Whether a touch once brought something else than LINE to the front: no photo is opened then. */
    private boolean ledAway;
    private int photosLeft;
    private int photosFailed;
    /** How many times as high as wide a photo may be that no button of LINE lies over; 0: not known. */
    private double photoHigh;
    private int photosLarge;
    private int pictureNumber;
    /** Where the window that was taken begins. */
    private int shownLeft;
    private int shownTop;

    @Override
    public List<String> pictures(List<Node> places, List<String> kinds) throws InterruptedException {
        List<String> taken = new ArrayList<String>();
        Bitmap shown = Build.VERSION.SDK_INT >= 30 ? screen() : null;
        for (Node place : places) {
            taken.add(shown == null ? null : picture(shown, place));
        }
        if (shown != null) {
            shown.recycle();
        }
        return taken;
    }

    private String picture(Bitmap shown, Node place) {
        int x = (int) (place.x - shownLeft);
        int y = (int) (place.y - shownTop);
        int width = (int) place.width;
        int height = (int) place.height;
        if (place.y < barHeight()) {
            return null;
        }
        if (x < 0 || y < 0 || width < 24 || height < 24 || x + width > shown.getWidth() || y + height > shown.getHeight()) {
            return null;
        }
        Bitmap part = Bitmap.createBitmap(shown, x, y, width, height);
        try {
            if (empty(part)) {
                return null;
            }
            return keep(part, "picture-");
        } finally {
            part.recycle();
        }
    }

    /** How the file of a photo as large as LINE shows it is called. */
    private static final String LARGE = "photo-";

    private String keep(Bitmap picture, String kind) {
        pictureNumber += 1;
        String name = kind + pictureNumber + ".jpg";
        try {
            FileOutputStream out = new FileOutputStream(new File(Server.inbox(this), name));
            try {
                return picture.compress(Bitmap.CompressFormat.JPEG, 90, out) ? name : null;
            } finally {
                out.close();
            }
        } catch (IOException full) {
            return null;
        }
    }

    private int barHeight() {
        Cover over = cover;
        return over == null ? 0 : over.barHeight();
    }

    @Override
    public String large(Node place, double y) throws InterruptedException {
        // What is touched is a slit down the middle: everywhere else this app takes the touches.
        double x = middle;
        if (ledAway || photosLeft <= 0 || photosFailed >= NOT_HAD || x < place.x + 8.0 || x > place.x + place.width - 8.0
                || photoHigh > 0.0 && place.height / place.width > photoHigh) {
            return null;
        }
        photosLeft -= 1;
        tap(x, y);
        String file = null;
        try {
            file = opened(place.height / place.width);
        } finally {
            leavePhoto();
        }
        if (file == null) {
            photosFailed += 1;
        } else {
            photosFailed = 0;
        }
        return file;
    }

    private String opened(double high) throws InterruptedException {
        long began = SystemClock.uptimeMillis();
        Bitmap before = null;
        boolean came = false;
        try {
            while (!stop && SystemClock.uptimeMillis() - began < (came ? 12000 : 3000)) {
                Thread.sleep(150);
                Viewer room = Viewer.of(orEmpty(look(true)), barHeight());
                if (room == null) {
                    continue;
                }
                came = true;
                if (high > room.high) {
                    photoHigh = room.high;
                    // (Not to be had for its height alone: others may be.)
                    photosFailed -= 1;
                    return null;
                }
                Bitmap shown = screen();
                if (shown == null) {
                    return null;
                }
                int left = Math.max(0, (int) room.x - shownLeft);
                int top = Math.max(0, (int) Math.ceil(room.y) - shownTop);
                Bitmap now = Bitmap.createBitmap(shown, left, top, Math.min((int) room.width, shown.getWidth() - left),
                        Math.min((int) room.height, shown.getHeight() - top));
                shown.recycle();
                boolean rests = !room.waits && before != null && before.sameAs(now);
                if (before != null) {
                    before.recycle();
                }
                before = now;
                if (rests) {
                    int[] dots = new int[now.getWidth() * now.getHeight()];
                    now.getPixels(dots, 0, now.getWidth(), 0, 0, now.getWidth(), now.getHeight());
                    int[] photo = Viewer.onBlack(dots, now.getWidth());
                    // One that fills the room goes on under the buttons.
                    if (photo == null || photo[3] >= now.getHeight() || photo[2] < 24 || photo[3] < 24) {
                        return null;
                    }
                    Bitmap part = Bitmap.createBitmap(now, photo[0], photo[1], photo[2], photo[3]);
                    String file = keep(part, LARGE);
                    if (part != now) {
                        part.recycle();
                    }
                    return file;
                }
            }
            return null;
        } finally {
            if (before != null) {
                before.recycle();
            }
        }
    }

    /** Back to the chat, and only as long as it is not there: once more would leave the chat too. */
    private void leavePhoto() throws InterruptedException {
        for (int tries = 0; tries < 4; tries++) {
            boolean pressed = false;
            long began = SystemClock.uptimeMillis();
            while (SystemClock.uptimeMillis() - began < 2500) {
                Node screen = orEmpty(look(true));
                if (screen.named(Phone.MESSAGE_LIST) != null) {
                    Thread.sleep(AFTER_PHOTO);
                    return;
                }
                if (!pressed && screen.named("zoom_image_view") != null) {
                    pressed = true;
                    performGlobalAction(GLOBAL_ACTION_BACK);
                }
                Thread.sleep(150);
            }
            if (!stop && !ledAway && orEmpty(look(true)).children.isEmpty()) {
                // Not LINE: what the touch opened is closed again, once, and none is opened after it.
                ledAway = true;
                android.util.Log.w("GlacierReader", "a photo led away from LINE");
                performGlobalAction(GLOBAL_ACTION_BACK);
            }
        }
    }

    /** One colour all over: LINE has not got the picture yet. Another look may have it. */
    private static boolean empty(Bitmap part) {
        int first = part.getPixel(part.getWidth() / 2, part.getHeight() / 2);
        for (int across = 1; across < 12; across++) {
            for (int down = 1; down < 12; down++) {
                int other = part.getPixel(part.getWidth() * across / 12, part.getHeight() * down / 12);
                for (int shift = 0; shift < 24; shift += 8) {
                    if (Math.abs((first >> shift & 0xff) - (other >> shift & 0xff)) > 12) {
                        return false;
                    }
                }
            }
        }
        return true;
    }

    /** What LINE shows now: its own window only, where Android can tell it from the others. */
    private Bitmap screen() throws InterruptedException {
        AccessibilityNodeInfo root = root();
        if (root == null || !LINE.contentEquals(String.valueOf(root.getPackageName()))) {
            return null;
        }
        boolean window = Build.VERSION.SDK_INT >= 34;
        Rect bounds = new Rect();
        root.getBoundsInScreen(bounds);
        shownLeft = window ? bounds.left : 0;
        shownTop = window ? bounds.top : 0;
        for (int tries = 0; tries < 6; tries++) {
            final CountDownLatch over = new CountDownLatch(1);
            final Bitmap[] got = {null};
            final int[] why = {0};
            TakeScreenshotCallback answer = new TakeScreenshotCallback() {
                @Override
                public void onSuccess(ScreenshotResult result) {
                    try {
                        Bitmap hard = Bitmap.wrapHardwareBuffer(result.getHardwareBuffer(), result.getColorSpace());
                        got[0] = hard == null ? null : hard.copy(Bitmap.Config.ARGB_8888, false);
                        result.getHardwareBuffer().close();
                    } catch (RuntimeException none) {
                        got[0] = null;
                    } finally {
                        over.countDown();
                    }
                }

                @Override
                public void onFailure(int errorCode) {
                    why[0] = errorCode;
                    over.countDown();
                }
            };
            try {
                if (window) {
                    takeScreenshotOfWindow(root.getWindowId(), atOnce, answer);
                } else {
                    takeScreenshot(0, atOnce, answer);
                }
            } catch (RuntimeException none) {
                return null;
            }
            over.await(3, TimeUnit.SECONDS);
            // (3: too shortly after the one before.)
            if (got[0] != null || why[0] != 3) {
                return got[0];
            }
            Thread.sleep(200);
        }
        return null;
    }

    // ---- The finger ----

    private void waitForUser() throws InterruptedException {
        Cover over = cover;
        while (over != null && over.touched()) {
            Thread.sleep(20);
        }
    }

    private void tap(double x, double y) throws InterruptedException {
        waitForUser();
        Path way = new Path();
        way.moveTo((float) x, (float) y);
        gesture(new GestureDescription.StrokeDescription(way, 0, 60, false));
    }

    /**
     * A finger put down, moved in a straight line and held still before it is lifted, so that
     * the list stops where the finger does and does not run on.
     */
    @Override
    public void drag(double x, double from, double to) throws InterruptedException {
        waitForUser();
        scrolled.set(0);
        told = false;
        Path way = new Path();
        way.moveTo((float) x, (float) from);
        way.lineTo((float) x, (float) to);
        GestureDescription.StrokeDescription stroke = new GestureDescription.StrokeDescription(way, 0, MOVE, true);
        if (!gesture(stroke)) {
            return;
        }
        Path rest = new Path();
        rest.moveTo((float) x, (float) to);
        rest.lineTo((float) x, (float) to + 1);
        gesture(stroke.continueStroke(rest, 0, HOLD, false));
    }

    private boolean gesture(GestureDescription.StrokeDescription stroke) throws InterruptedException {
        final CountDownLatch over = new CountDownLatch(1);
        final boolean[] done = {false};
        GestureDescription gesture = new GestureDescription.Builder().addStroke(stroke).build();
        boolean taken = dispatchGesture(gesture, new GestureResultCallback() {
            @Override
            public void onCompleted(GestureDescription gestureDescription) {
                done[0] = true;
                over.countDown();
            }

            @Override
            public void onCancelled(GestureDescription gestureDescription) {
                over.countDown();
            }
        }, main);
        if (!taken) {
            return false;
        }
        over.await(4, TimeUnit.SECONDS);
        return done[0];
    }

    @Override
    public Double scrolled() {
        // Android counts a list as scrolled further the further down it shows: the rows then
        // moved up the screen.
        return told ? Double.valueOf(-(double) scrolled.get()) : null;
    }

    @Override
    public boolean stopping() {
        return stop;
    }

    @Override
    public void pause(long milliseconds) throws InterruptedException {
        Thread.sleep(milliseconds);
    }

    @Override
    public void progress(int lines, LocalDate oldest) {
        State.lines(linesBefore + lines);
        if (oldest != null) {
            back = oldest;
        }
    }
}
