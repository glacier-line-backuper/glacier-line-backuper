package app.glacier.linebackuper;

import java.time.LocalDate;
import java.util.ArrayList;
import java.util.List;

/** Reads the chat LINE shows, from its newest message back to its beginning. */
final class Reader {
    /** The screen the chat is read from, and the finger that moves its list. */
    interface Screen {
        /** Everything on screen once nothing on it moves any more; null if there is no window. */
        Node look() throws InterruptedException;

        /** A finger put down at `from`, moved to `to` and held still before it is lifted. */
        void drag(double x, double from, double to) throws InterruptedException;

        /**
         * How far the rows went down the screen since the last drag, as the device tells it;
         * null where it does not tell.
         */
        Double scrolled();

        /** Whether the run is to end, keeping what was read. */
        boolean stopping();

        void pause(long milliseconds) throws InterruptedException;

        /** Told while the run goes: the lines gathered so far and the oldest day in view. */
        void progress(int lines, LocalDate oldest);

        /**
         * The pictures of what stands at these places of the screen, each as the name of its
         * file, null where there is none to be had.
         */
        List<String> pictures(List<Node> places, List<String> kinds) throws InterruptedException;

        /** A photo as large as LINE shows it once it is touched at this height; null where that is not to be had. */
        String large(Node place, double y) throws InterruptedException;
    }

    /** LINE shows its days or times in words that are not understood. */
    static final class NotUnderstood extends Exception {
        /** The words for a day or a time, as LINE shows them. */
        final String words;

        NotUnderstood(String words) {
            super("a day or a time is not understood");
            this.words = words;
        }
    }

    /** No chat is on screen. */
    static final class NoChat extends Exception {
        NoChat() {
            super("LINE shows no chat");
        }
    }

    private final Screen screen;
    private final LocalDate today;
    /** Stop after this long, keeping what was read; 0 for no limit. */
    private final long limitMillis;
    private double listX;
    private double listY;
    private double listWidth;
    private double listHeight;
    /** The day or time of the last look that is not understood; null if there is none. */
    private String strange;
    /** Whether the chat left the screen while it was read. */
    boolean left;
    /** Where the time went, for whoever measures a run. */
    int looks;
    /** Whether reading begins where the chat stands, not at the newest message. */
    boolean fromHere;
    int looksGoingDown;
    int steppedBack;
    /** One line a look, numbers only, for whoever looks for a fault; null: not kept. */
    StringBuilder trace;
    /** Every look as it was read, words and all, where asked for: to join them again without the phone. */
    StringBuilder kept;
    int looksWithNothingNew;
    /** Looks taken again because their rows lay over each other, and those that stayed so. */
    int looksAgain;
    int looksTorn;
    int looksGuessed;
    int looksTold;
    double pixelsMoved;
    double pixelsAsked;
    double listHeightSeen;
    long nanosParsing;
    long nanosJoining;
    long millisGoingDown;
    long millisReading;
    /** The part of the list's height the list is moved by between two looks. */
    double stepPart = 0.65;
    /**
     * How many lines are read of LINE between two starts of it. LINE keeps what it has loaded,
     * and at the limit Android sets its memory it ends: seen after some 7,000 lines, in a LINE
     * from which chats had been read before.
     */
    static final int LINES_PER_START = 3000;

    /**
     * The same for a phone on which an app like LINE may take `megabytes` of memory: up to six
     * tenths of it. Measured on a phone that allows 512: 50 when a chat is open, and up to 70
     * more for every 1,000 lines.
     */
    static int linesFor(int megabytes) {
        if (megabytes <= 0) {
            return LINES_PER_START;
        }
        int lines = (int) ((megabytes * 0.6 - 50.0) * 1000.0 / 70.0);
        return Math.max(300, Math.min(lines / 100 * 100, 5000));
    }
    /** The first day that is asked for: older ones are left out; null for all of the chat. */
    LocalDate since;
    /** How many lines this run may read; 0 is no limit. */
    int mostLines;
    /** What went wrong while the list was read; what was read until then is kept. */
    RuntimeException failed;

    Reader(Screen screen, LocalDate today, long limitMillis) {
        this.screen = screen;
        this.today = today;
        this.limitMillis = limitMillis;
    }

    /** The rows in view; null once the chat is no longer on screen. */
    private List<Strip.Seen> rows(boolean top, boolean bottom) throws InterruptedException {
        List<Strip.Seen> now = rowsAtOnce(top, bottom);
        // Every row is asked for on its own, and LINE may lay its list out anew in between:
        // some rows are then told where they were before and some where they are now, and lie
        // over each other. No screen shows that, so such a look is taken again.
        for (int tries = 0; Strip.overlap(now); tries++) {
            if (tries >= 12) {
                looksTorn += 1;
                break;
            }
            looksAgain += 1;
            screen.pause(30 + 20 * tries);
            now = rowsAtOnce(top, bottom);
        }
        return now;
    }

    /** What lay over the list at the last look. */
    private List<Node> over = new ArrayList<Node>();
    /** A picture of which more is hidden waits until it is seen better. */
    private static final double MOST_HIDDEN = 0.25;

    private List<Strip.Seen> rowsAtOnce(boolean top, boolean bottom) throws InterruptedException {
        Node root = screen.look();
        long began = System.nanoTime();
        looks += 1;
        try {
            Node list = root == null ? null : root.named(Phone.MESSAGE_LIST);
            if (list == null) {
                return null;
            }
            over = Phone.over(root, list);
            strange = null;
            for (Node row : list.children) {
                if (strange == null) {
                    strange = Phone.strangeWords(row, today);
                }
            }
            return Strip.seen(list.children, listY, listY + listHeight, today, top, bottom);
        } finally {
            nanosParsing += System.nanoTime() - began;
        }
    }

    private void scroll(double distance) throws InterruptedException {
        double room = listHeight * 0.8;
        distance = Math.max(-room, Math.min(room, distance));
        double from = listY + listHeight / 2.0 - distance / 2.0;
        // LINE lays an announcement, and in some chats an advertisement, over the top of the
        // list: a finger put down on those moves nothing. So it is put down under them.
        double highest = listY + listHeight * Phone.NOT_TOUCHED;
        if (distance > 0.0 && from < highest) {
            from = highest;
            distance = Math.min(distance, listY + listHeight * 0.97 - from);
        }
        screen.drag(listX + listWidth / 2.0, from, from + distance);
    }

    private static String told(List<Strip.Seen> rows) {
        StringBuilder all = new StringBuilder();
        for (Strip.Seen row : rows) {
            all.append(row.all()).append('@').append(row.top).append('+').append(row.height).append('\n');
        }
        return all.toString();
    }

    private static LocalDate oldestDay(List<Strip.Seen> rows, LocalDate today) {
        for (Strip.Seen row : rows) {
            LocalDate day = row.day(today);
            if (day != null) {
                return day;
            }
        }
        return null;
    }

    /** Have pictures taken of what this look shows and there is none of yet. */
    private void take(List<Strip.Seen> now) throws InterruptedException {
        List<Node> places = new ArrayList<Node>();
        List<String> kinds = new ArrayList<String>();
        List<Item> items = new ArrayList<Item>();
        for (Strip.Seen row : now) {
            if (row.picture != null && row.place != null && row.place.row == row && row.item.picture == null
                    && Phone.hidden(row.picture, over) <= MOST_HIDDEN) {
                places.add(row.picture);
                kinds.add(row.item.pictureKind);
                items.add(row.item);
            }
        }
        if (places.isEmpty()) {
            return;
        }
        List<String> taken = screen.pictures(places, kinds);
        // What is seen after them has to stand where it did: else they may be of something else.
        List<Strip.Seen> after = rowsAtOnce(false, false);
        for (int at = 0; at < items.size(); at++) {
            if (stands(after, items.get(at), places.get(at))) {
                items.get(at).picture = taken.get(at);
            }
        }
        // The newest first, which stand lowest: only so many of a chat are opened.
        for (int at = items.size() - 1; at >= 0 && !screen.stopping(); at--) {
            if (items.get(at).picture == null || !Phone.opens(places.get(at))
                    || !stands(rowsAtOnce(false, false), items.get(at), places.get(at))
                    || Phone.hidden(places.get(at), over) > 0.0) {
                continue;
            }
            double y = Phone.touchable(places.get(at), listY, listHeight);
            String large = Double.isNaN(y) ? null : screen.large(places.get(at), y);
            if (large != null) {
                items.get(at).picture = large;
            }
        }
    }

    /** Whether this message's picture is at this place. */
    private static boolean stands(List<Strip.Seen> rows, Item item, Node place) {
        for (Strip.Seen row : rows == null ? new ArrayList<Strip.Seen>() : rows) {
            Node there = row.picture;
            if (there != null && there.x == place.x && there.y == place.y && there.width == place.width
                    && there.height == place.height && row.item.key().equals(item.key())) {
                return true;
            }
        }
        return false;
    }

    /** Put what the looks gave into the transcript. */
    private List<Item> gather(Strip strip, Transcript transcript) {
        // Rows that would not come to rest may have been put wrong.
        transcript.gaps += strip.gaps + looksTorn;
        List<Item> items = strip.oldestFirst();
        // A message of which only a part could be read is a gap too, and is told as one.
        transcript.gaps += strip.loose;
        // A chat begins with the divider of its first day. Where it was read to its beginning
        // and messages stand over the first divider that was seen, they have no day and cannot
        // be written: that is a place where the chat is not whole.
        if (transcript.reachedStart && Transcript.undated(items) > 0) {
            transcript.gaps += 1;
        }
        for (Transcript.Line line : Transcript.toLines(new ArrayList<Item>(items), today, transcript.title)) {
            if (since == null || !line.date.isBefore(since)) {
                transcript.lines.add(line);
            }
        }
        return items;
    }

    Transcript read() throws NoChat, NotUnderstood, InterruptedException {
        Node root = screen.look();
        Node list = root == null ? null : root.named(Phone.MESSAGE_LIST);
        if (list == null) {
            throw new NoChat();
        }
        listX = list.x;
        listY = list.y;
        listWidth = list.width;
        listHeight = list.height;
        Node header = root.named(Phone.CHAT_TITLE);
        Transcript transcript = new Transcript();
        transcript.title = header == null ? "" : header.text;

        long began = System.currentTimeMillis();
        // To the newest message first: the chat may stand further up. Not where a reading goes on
        // from a day the user went to.
        transcript.fromHere = fromHere;
        String before = null;
        int same = 0;
        for (int tries = 0; tries < 5000 && !fromHere; tries++) {
            List<Strip.Seen> now = rows(true, true);
            if (now == null) {
                throw new NoChat();
            }
            String reads = told(now);
            Double went = tries == 0 ? null : screen.scrolled();
            if (screen.stopping()) {
                break;
            }
            // The same rows at the same places: the list is at its end, unless the device
            // says it moved. Inside one message higher than the list every look is the same
            // while the list moves, so one such row alone is believed only after many looks.
            if (reads.equals(before) && (went == null || Math.abs(went) < 1.0)) {
                same += 1;
                if (now.size() > 1 || same >= 12) {
                    break;
                }
            } else {
                same = 0;
            }
            before = reads;
            scroll(-listHeight * 3.0);
        }

        looksGoingDown = looks;
        millisGoingDown = System.currentTimeMillis() - began;
        // The time allowed is for reading: getting to the newest message is not counted.
        long started = System.currentTimeMillis();
        // Then back in time, a part of a screen at a time, until the app has nothing older.
        double fullStep = Math.round(listHeight * stepPart);
        double step = fullStep;
        Strip strip = new Strip();
        strip.fromHere = fromHere;
        double asked = 0.0;
        // How far the device says the list has moved since the last look that was taken in.
        Double told = 0.0;
        int still = 0;
        long stillSince = System.currentTimeMillis();
        // How often in a row a look could not be joined to the one before.
        int lost = 0;
        // The list stands at its end now, so the row at its lower edge is whole.
        boolean bottom = !fromHere;
        String shown = null;
        // How many looks in a row brought nothing new: a list that seems to move and shows
        // nothing new is not followed for ever.
        int barren = 0;
        try {
            while (true) {
                List<Strip.Seen> now = rows(false, bottom);
                if (now == null) {
                    left = true;
                    transcript.ended = Transcript.Ended.LEFT;
                    break;
                }
                if (strange != null) {
                    // Reading on would put messages under a wrong day or leave them out. What was
                    // read before is good and is kept, and that older ones are missing is told.
                    boolean dated = false;
                    for (Strip.Placed row : strip.rows) {
                        dated |= row.row.day(today) != null;
                    }
                    if (!dated) {
                        throw new NotUnderstood(strange);
                    }
                    transcript.ended = Transcript.Ended.WORDS;
                    transcript.gaps += 1;
                    break;
                }
                bottom = false;
                Double device = screen.scrolled();
                told = told == null || device == null ? null : Double.valueOf(told + device);
                // What the device tells is more exact than what the finger was asked to do.
                double expected = told != null ? told : asked;
                strip.sure = told != null && strip.begun;
                // A look that shows just what the last one did, each row where it was: the list
                // did not move, whatever rows that read alike seem to say.
                String shows = told(now);
                strip.rests = strip.begun && shows.equals(shown) && (told == null || Math.abs(told) < 1.0);
                shown = shows;
                // The list went further than this look can be joined to the last one (LINE put
                // older messages in, or pictures took their room): go back towards the last look
                // until one joins, then on in smaller steps, rather than lose what lies between.
                // (Where the device tells the way, rows known from before join too, and going
                // back always comes to such.)
                long joining = System.nanoTime();
                boolean apart = strip.joins(now, expected) == null && lost < (strip.sure ? 20 : 6);
                nanosJoining += System.nanoTime() - joining;
                if (apart) {
                    lost += 1;
                    steppedBack += 1;
                    if (trace != null) {
                        trace.append(looks).append(" apart told=").append(told).append(" expected=").append(expected)
                                .append(" rows=").append(now.size()).append('\n');
                    }
                    step = Math.max(Math.round(step / 2.0), Math.round(listHeight * 0.15));
                    double back = Math.round(listHeight * 0.3);
                    scroll(-back);
                    // From the last look taken in to the next one the list goes this far.
                    asked -= back;
                    continue;
                }
                boolean wentBack = lost > 0;
                lost = 0;
                LocalDate oldest = oldestDay(now, today);
                joining = System.nanoTime();
                boolean against = trace != null && strip.begun && strip.sure && strip.contradicted(now, expected);
                String byRow = against ? strip.offsets(now, expected) : "";
                int clashesBefore = strip.clashes;
                if (kept != null) {
                    kept.append("look\t").append(expected).append('\t').append(strip.sure).append('\t').append(strip.rests).append('\n');
                    for (Strip.Seen row : now) {
                        kept.append(row.line()).append('\n');
                    }
                }
                Double moved = strip.add(now, expected);
                nanosJoining += System.nanoTime() - joining;
                // (The list still rests: nothing moves it but this.)
                take(now);
                if (strip.gained == 0) {
                    looksWithNothingNew += 1;
                }
                if (moved == null) {
                    looksGuessed += 1;
                } else {
                    pixelsMoved += Math.abs(moved);
                }
                pixelsAsked += Math.abs(asked);
                if (told != null) {
                    looksTold += 1;
                }
                if (trace != null) {
                    // Numbers only: nothing of what a row says.
                    trace.append(looks).append(" asked=").append(Math.round(asked)).append(" told=").append(told)
                            .append(" moved=").append(moved).append(" gained=").append(strip.gained)
                            .append(" rows=").append(now.size()).append(" against=").append(against)
                            .append(" clashes=").append(strip.clashes - clashesBefore)
                            .append(" top=").append(now.isEmpty() ? -1 : Math.round(now.get(0).top))
                            .append(" all=").append(strip.rows.size()).append(against ? " by row " + byRow : "").append('\n');
                }
                told = 0.0;
                screen.progress(strip.entries(), oldest);
                if (since != null && oldest != null && oldest.isBefore(since)) {
                    transcript.ended = Transcript.Ended.SINCE;
                    break;
                }
                // At the beginning LINE may still be fetching older messages: give it a few tries.
                // The list gives a little there and springs back (some 40 points of 1800 on LINE for
                // Android 17), so a small part of what was asked for counts as not having moved.
                // (Not after going back: there a short way is what was wanted.)
                double give = wentBack ? 1.0 : Math.max(1.0, Math.min(asked * 0.3, listHeight * 0.04));
                // (Where the device tells that the list went, it is not its beginning, though a photo
                // that fell together may make it look just as it did before.)
                boolean went = strip.sure && Math.abs(expected) > listHeight * 0.1;
                still = strip.gained == 0 && moved != null && Math.abs(moved) < give && !went ? still + 1 : 0;
                if (still <= 1) {
                    stillSince = System.currentTimeMillis();
                }
                if (still >= 5 || (still >= 3 && System.currentTimeMillis() - stillSince > 4000)) {
                    transcript.reachedStart = true;
                    transcript.ended = Transcript.Ended.BEGINNING;
                    // The list stands at its beginning, so the row at its upper edge is whole.
                    // It may just be springing back: the look is laid where its rows say.
                    List<Strip.Seen> first = rows(true, false);
                    if (first != null) {
                        strip.sure = false;
                        strip.rests = false;
                        strip.add(first, 0.0);
                    }
                    break;
                }
                barren = strip.gained == 0 ? barren + 1 : 0;
                if (barren >= 40) {
                    transcript.ended = Transcript.Ended.STUCK;
                    transcript.gaps += 1;
                    break;
                }
                if (screen.stopping()) {
                    transcript.ended = Transcript.Ended.STOPPED;
                    break;
                }
                if (limitMillis > 0 && System.currentTimeMillis() - started > limitMillis) {
                    transcript.ended = Transcript.Ended.TIME;
                    break;
                }
                if (mostLines > 0 && strip.entries() >= mostLines) {
                    transcript.ended = Transcript.Ended.LINES;
                    break;
                }
                if (moved != null) {
                    step = Math.min(Math.round(step * 1.5), fullStep);
                }
                if (barren >= 6 && still == 0) {
                    // Expired photos that fall together can throw the list back to where it was,
                    // each time the same way: steps of other lengths get over them.
                    // (Longer ones too: a photo that falls together stays in view only then.)
                    step = Math.round(fullStep * new double[] {1.0, 1.3, 0.76, 1.55, 0.52}[barren % 5]);
                }
                asked = step;
                scroll(step);
                if (still > 0) {
                    // LINE may be fetching older messages: that takes its time on any screen.
                    screen.pause(900);
                }
            }
        } catch (RuntimeException error) {
            // Better what was read until here, with a gap told, than nothing.
            failed = error;
            transcript.ended = Transcript.Ended.FAILED;
            transcript.gaps += 1;
        }

        millisReading = System.currentTimeMillis() - started;
        listHeightSeen = listHeight;
        long joining = System.nanoTime();
        List<Item> items = gather(strip, transcript);
        if (trace != null) {
            trace.append("parts not kept: ").append(strip.loose).append(", with so many newer:");
            for (int place : strip.loosePlaces) {
                int newer = 0;
                for (Item item : items.subList(place, items.size())) {
                    newer += item.kind == Item.DATE || item.kind == Item.DAY_WITHOUT_YEAR ? 0 : 1;
                }
                trace.append(' ').append(newer);
            }
            trace.append('\n');
        }
        nanosJoining += System.nanoTime() - joining;
        return transcript;
    }
}
