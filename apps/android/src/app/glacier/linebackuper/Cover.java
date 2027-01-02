package app.glacier.linebackuper;

import android.content.Context;
import android.graphics.Typeface;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

/**
 * What lies over LINE while a chat is read: how far it is, Stop, and Hide cover. Hidden, a small
 * bar is left at the top and LINE is seen at work. When the reading ends, the bar says how, until
 * it is closed: a cover that only went away would look as if the backup had broken off.
 *
 * Either way a touch does not reach LINE, but the reader's own finger has to. So the picture
 * itself takes no touch at all; two windows with nothing in them but the buttons take them, left
 * and right of a slit of a few pixels down the middle of the list, and the reader's finger goes
 * down in that slit. (Letting every touch through for the time of a gesture would let the
 * user's through as well, some hundred times a minute.)
 */
final class Cover {
    /** What the service knows of the run. */
    interface Run {
        /** Messages read in this run. */
        int lines();

        /** Which chat is read, and how many were; empty while none is. */
        String chat();

        /** The oldest day reached, in words; null while there is none. */
        String day();

        long seconds();

        boolean stopping();

        void stop();
    }

    private static final int TYPE_ACCESSIBILITY_OVERLAY = 2032;
    private static final int NOT_FOCUSABLE = 0x8;
    private static final int NOT_TOUCHABLE = 0x10;
    private static final int NOT_TOUCH_MODAL = 0x20;
    private static final int KEEP_SCREEN_ON = 0x80;
    private static final int TRANSLUCENT = -3;
    private static final int TOP_LEFT = 0x30 | 0x3;
    /** How wide the slit is, in pixels. */
    private static final int SLIT = 4;

    private final Context context;
    private final WindowManager windows;
    private final Run run;
    private final Look look;
    private final int middle;
    private final int awake;
    private final Handler main = new Handler(Looper.getMainLooper());

    /** The windows, the lower ones first; null while they are not there. */
    private View picture;
    private LinearLayout left;
    private LinearLayout right;
    private volatile View bar;
    private TextView count;
    private TextView where;
    private TextView time;
    private TextView hint;
    private TextView short1;
    private TextView short2;
    private Button stopLeft;
    private Button stopBar;
    private Button hide;
    private boolean gone;
    private boolean coverable;
    /** When a finger came down on one of the windows; 0 while there is none. */
    private volatile long touched;

    /**
     * Whether the user's finger is on the cover. A gesture of a service takes a touch that is
     * going on away from its window: the reader waits, or Stop would often do nothing.
     */
    boolean touched() {
        long since = touched;
        return since != 0 && SystemClock.uptimeMillis() - since < 3000;
    }

    /** A column that tells of a finger on it, wherever it is. */
    private final class Under extends LinearLayout {
        Under() {
            super(Cover.this.context);
            setOrientation(1);
        }

        @Override
        public boolean dispatchTouchEvent(MotionEvent event) {
            int what = event.getActionMasked();
            if (what == 0) {
                touched = SystemClock.uptimeMillis();
            } else if (what == 1 || what == 3) {
                touched = 0;
            }
            return super.dispatchTouchEvent(event);
        }
    }

    /** `middle` is where the reader's finger goes down. To be called where views may be made. */
    Cover(Context context, double middle, boolean awake, Run run) {
        this.context = context;
        this.run = run;
        this.middle = (int) Math.round(middle);
        this.awake = awake ? KEEP_SCREEN_ON : 0;
        windows = (WindowManager) context.getSystemService("window");
        look = new Look(context);
    }

    /**
     * `covered`: whether LINE may be covered at all. Else there is only the bar, as what lies over
     * LINE would be on the pictures.
     */
    void show(boolean covered) {
        coverable = covered;
        // First the hands off LINE, then what is seen; a window added later lies higher.
        picture = picture();
        windows.addView(picture, place(0, Look.MATCH, Look.MATCH, NOT_TOUCHABLE | awake));
        left = side();
        right = side();
        stopLeft = look.button(Words.of("停止", "Stop"), true, stopped);
        hide = look.button(Words.of("隱藏遮罩", "Hide cover"), false, new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                covered(false);
            }
        });
        left.addView(stopLeft, button(24, 8));
        right.addView(hide, button(8, 24));
        windows.addView(left, place(0, middle - SLIT / 2, Look.MATCH, awake));
        int rest = context.getResources().getDisplayMetrics().widthPixels - middle - SLIT / 2;
        windows.addView(right, place(middle + SLIT / 2, Math.max(1, rest), Look.MATCH, 0));
        bar = bar();
        windows.addView(bar, place(0, Look.MATCH, Look.WRAP, awake));
        covered(covered);
        tick.run();
    }

    private WindowManager.LayoutParams place(int x, int width, int height, int flags) {
        WindowManager.LayoutParams place = new WindowManager.LayoutParams(width, height, TYPE_ACCESSIBILITY_OVERLAY,
                NOT_FOCUSABLE | NOT_TOUCH_MODAL | flags, TRANSLUCENT);
        place.gravity = TOP_LEFT;
        place.x = x;
        return place;
    }

    private LinearLayout.LayoutParams button(int before, int after) {
        LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(Look.MATCH, Look.WRAP);
        place.leftMargin = look.dp(before);
        place.rightMargin = look.dp(after);
        return place;
    }

    /** Takes every touch and does nothing with it, but for the button at its foot. */
    private LinearLayout side() {
        LinearLayout side = new Under();
        side.setClickable(true);
        side.setGravity(0x50);
        side.setPadding(0, 0, 0, look.dp(32));
        return side;
    }

    private View picture() {
        LinearLayout all = look.column();
        all.setGravity(Look.MIDDLE);
        all.setBackgroundColor(look.ground);
        // Room for the buttons, which are windows of their own.
        all.setPadding(look.dp(32), look.dp(24), look.dp(32), look.dp(112));
        all.addView(look.logo(72));
        add(all, look.text(Words.of("備份進行中", "Backup in progress"), 24, look.ink, true), 16);
        count = look.text("", 20, look.main, true);
        add(all, count, 20);
        where = look.text("", 16, look.ink, false);
        add(all, where, 6);
        time = look.text("", 15, look.soft, false);
        add(all, time, 6);
        hint = look.text("", 15, look.soft, false);
        add(all, hint, 28);
        return all;
    }

    private void add(LinearLayout into, TextView view, int room) {
        view.setGravity(Look.MIDDLE);
        into.addView(view, look.under(room));
    }

    private View bar() {
        LinearLayout all = new Under();
        all.setPadding(look.dp(16), look.dp(10), look.dp(12), look.dp(10));
        all.setBackground(look.shape(look.card, 0, look.line));
        // A touch between the buttons ends here too.
        all.setClickable(true);
        short1 = look.text("", 14, look.ink, true);
        short1.setTypeface(Typeface.DEFAULT_BOLD);
        all.addView(short1, look.under(0));
        LinearLayout row = look.row();
        short2 = look.text("", 14, look.soft, false);
        row.addView(short2, look.part(0));
        stopBar = look.button(Words.of("停止", "Stop"), true, stopped);
        stopBar.setTextSize(15);
        LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(Look.WRAP, Look.WRAP);
        place.leftMargin = look.dp(8);
        row.addView(stopBar, place);
        Button show = look.button(Words.of("顯示遮罩", "Show cover"), false, new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                covered(true);
            }
        });
        place = new LinearLayout.LayoutParams(Look.WRAP, Look.WRAP);
        place.leftMargin = look.dp(8);
        if (coverable) {
            row.addView(show, place);
        }
        all.addView(row, look.under(6));
        return all;
    }

    private final View.OnClickListener stopped = new View.OnClickListener() {
        @Override
        public void onClick(View view) {
            run.stop();
            tell();
        }
    };

    private void covered(boolean on) {
        picture.setVisibility(on ? 0 : 4);
        stopLeft.setVisibility(on ? 0 : 4);
        hide.setVisibility(on ? 0 : 4);
        bar.setVisibility(on ? 8 : 0);
    }

    private void tell() {
        String day = run.day();
        long seconds = run.seconds();
        String lines = run.lines() == 0 ? Words.of("正在準備…", "Getting ready…") : Words.of("已讀 ", "") + String.format(java.util.Locale.ROOT, "%,d", run.lines())
                + Words.of(" 則訊息", " messages read");
        String back = day == null ? "" : Words.of("讀到 ", "Back to ") + day;
        String clock = clock(seconds);
        write(count, lines);
        String chat = run.chat();
        write(where, chat.isEmpty() ? back : back.isEmpty() ? chat : chat + "\n" + back);
        write(time, Words.of("經過時間 ", "Time ") + clock);
        boolean stopping = run.stopping();
        write(hint, stopping ? Words.of("正在停止並存檔…", "Stopping and saving…")
                : Words.of("這段時間請不要操作 LINE。\n按「停止」會保留讀到的訊息，讀完的聊天下次不用重讀。",
                        "Please do not use LINE until it finishes.\nIf you stop, what was read is kept, and chats read to the end are not read again."));
        write(short1, stopping ? Words.of("正在停止並存檔…", "Stopping and saving…")
                : Words.of("備份進行中，請不要操作 LINE", "Backing up. Please do not use LINE"));
        write(short2, lines + "\n" + (back.isEmpty() ? "" : back + "  ") + clock);
        if (stopping) {
            stopLeft.setEnabled(false);
            stopBar.setEnabled(false);
            stopLeft.setAlpha(0.5f);
            stopBar.setAlpha(0.5f);
        }
    }

    /** Only what changed is drawn anew: LINE needs the time. */
    private static void write(TextView view, String words) {
        if (!words.contentEquals(view.getText())) {
            view.setText(words);
        }
    }

    static String clock(long seconds) {
        return seconds < 3600 ? String.format(java.util.Locale.ROOT, "%d:%02d", seconds / 60, seconds % 60)
                : String.format(java.util.Locale.ROOT, "%d:%02d:%02d", seconds / 3600, seconds / 60 % 60, seconds % 60);
    }

    private final Runnable tick = new Runnable() {
        @Override
        public void run() {
            if (!gone) {
                tell();
                main.postDelayed(this, 500);
            }
        }
    };

    /** The reading ended: LINE is given back, and a bar at the top says what came of it. */
    void finish(String title, boolean good, String words, View.OnClickListener open, View.OnClickListener close) {
        remove();
        LinearLayout all = look.column();
        all.setPadding(look.dp(16), look.dp(12), look.dp(16), look.dp(12));
        all.setBackground(look.shape(look.card, 0, look.line));
        all.setClickable(true);
        all.addView(look.text(title, 19, good ? look.good : look.main, true), look.under(0));
        all.addView(look.text(words, 15, look.ink, false), look.under(4));
        LinearLayout row = look.row();
        row.addView(look.button(Words.of("查看備份", "See the backup"), true, open), look.part(0));
        row.addView(look.button(Words.of("關閉", "Close"), false, close), look.part(8));
        all.addView(row, look.under(10));
        windows.addView(all, place(0, Look.MATCH, Look.WRAP, 0));
        bar = all;
    }

    /** How far down the bar reaches; 0 while LINE is covered as a whole. */
    int barHeight() {
        View now = bar;
        return now == null || coverable ? 0 : now.getHeight();
    }

    void remove() {
        gone = true;
        main.removeCallbacks(tick);
        View[] there = {bar, right, left, picture};
        bar = null;
        right = null;
        left = null;
        picture = null;
        for (View view : there) {
            try {
                if (view != null) {
                    windows.removeViewImmediate(view);
                }
            } catch (RuntimeException already) {
                // It never came up, or Android took it away with the service.
            }
        }
    }
}
