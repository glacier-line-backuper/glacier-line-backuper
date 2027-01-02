package app.glacier.linebackuper;

import java.time.LocalDate;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.List;

/**
 * The rows of one chat, gathered from many looks at a list that is moved in between.
 *
 * A list shows only the rows in view, and the same words may stand in several rows (three
 * photos in a row read the same). So the looks are joined by place, not by words: rows seen in
 * two looks tell how far the list has moved, and that puts every row of the new look in its
 * place.
 */
final class Strip {
    static final double SAME_PLACE = 3.0;

    /** A row as it was seen in one look: an item, or a part of a message cut off by an edge. */
    static final class Seen {
        /** What the row reads as: rows are told apart and found again by it. */
        String text;
        double top;
        double height;
        Item item;
        /** The part of a message, where the row was cut off; `upper` says which end. */
        Piece piece;
        boolean upper;
        /** Where it was put. */
        Placed place;
        /** The picture it shows, where all of it is in view. */
        Node picture;

        boolean whole() {
            return piece == null;
        }

        /** The end of the row that is where it seems to be. */
        double anchor() {
            return piece != null && !upper ? top + height : top;
        }

        /** The day this row starts, if it is a day divider. */
        LocalDate day(LocalDate today) {
            if (item == null) {
                return null;
            }
            if (item.kind == Item.DATE) {
                return item.date;
            }
            if (item.kind == Item.DAY_WITHOUT_YEAR) {
                return Parse.latestNotAfter(item.month, item.day, today);
            }
            return null;
        }

        /** The row as one line of text, and back: for looks kept to be joined again. */
        String line() {
            int sender = item != null ? item.sender : piece.sender;
            LocalDate date = item != null ? item.date : null;
            Object[] all = {item == null ? "part" : "item", top, height, upper, item == null ? 0 : item.kind, date,
                    item == null ? 0 : item.month, item == null ? 0 : item.day, sender, item != null ? item.name : piece.name,
                    item != null ? item.text : piece.text, piece == null ? null : piece.said, item != null ? item.time : piece.time};
            StringBuilder out = new StringBuilder();
            for (Object one : all) {
                String word = one == null ? "\\0" : one.toString().replace("\\", "\\\\").replace("\n", "\\n").replace("\r", "\\r").replace("\t", "\\t");
                out.append(out.length() == 0 ? "" : "\t").append(word);
            }
            return out.toString();
        }

        /** Everything the row holds, for telling whether two are the same thing. */
        String all() {
            return piece == null ? "item " + item.key() : "piece " + upper + " " + piece.key();
        }
    }

    /** A row with its place in the whole chat. */
    static final class Placed {
        double at;
        double height;
        Seen row;

        /** The same row, seen again: a picture taken of it before is kept. */
        void now(Seen seen) {
            if (row != null && row.item != null && seen.item != null && seen.item.picture == null
                    && row.item.pictureKind != null && row.item.pictureKind.equals(seen.item.pictureKind)) {
                seen.item.picture = row.item.picture;
            }
            row = seen;
        }
    }

    /**
     * What the rows in view hold. A phone tells only the part of a row that is in view: a row
     * cut off by the edge of the list may lack its sender or its time, and its place is not its
     * real one. `top` and `bottom` say whether the rows at those edges are known to be whole.
     */
    static List<Seen> seen(List<Node> rows, double listY, double listBottom,
            LocalDate today, boolean top, boolean bottom) {
        List<Seen> all = new ArrayList<Seen>();
        for (Node row : rows) {
            List<Phone.Found> found = Phone.entries(row, today);
            if (found.isEmpty()) {
                // Of a row too little may be in view to tell what it is: that is no line.
                if (Phone.isRow(row)) {
                    continue;
                }
                for (Node node : row.walk()) {
                    if (node.isText() && !node.text.isEmpty()) {
                        Seen line = new Seen();
                        LocalDate date = Parse.date(node.text);
                        line.item = date != null ? Item.date(date) : Item.notice(node.text.trim());
                        line.text = line.item.key();
                        line.top = row.y;
                        line.height = row.height;
                        all.add(line);
                        break;
                    }
                }
                continue;
            }
            for (Phone.Found one : found) {
                // An edge the list is known to end at cuts nothing off.
                boolean cutAtTop = !top && one.y <= listY + 1.0;
                boolean cutAtBottom = !bottom && one.y + one.height >= listBottom - 1.0;
                if (cutAtTop || cutAtBottom) {
                    // Of a message what is in view is kept: one higher than the list is never
                    // in view as a whole, and is put together from its parts in the end.
                    if (one.piece != null && cutAtTop != cutAtBottom) {
                        Seen part = new Seen();
                        part.piece = one.piece;
                        part.upper = cutAtBottom;
                        part.text = "part of " + (one.piece.said != null ? one.piece.said : one.piece.text);
                        part.top = one.y;
                        part.height = one.height;
                        all.add(part);
                    }
                    continue;
                }
                // A message whose time is not on screen (yet) is no line between messages.
                if (one.piece != null && one.item.kind == Item.NOTICE) {
                    continue;
                }
                Seen whole = new Seen();
                whole.item = one.item;
                whole.text = one.item.key();
                whole.top = one.y;
                whole.height = one.height;
                if (one.picture != null && one.picture.y >= listY && one.picture.y + one.picture.height <= listBottom) {
                    whole.picture = one.picture;
                }
                all.add(whole);
            }
        }
        return all;
    }

    /** How many messages and notices were seen whole so far. */
    int entries() {
        int count = 0;
        for (Placed row : rows) {
            Item item = row.row.item;
            count += item != null && item.kind != Item.DATE && item.kind != Item.DAY_WITHOUT_YEAR ? 1 : 0;
        }
        return count;
    }

    /** Whether the first look was somewhere in the chat, not at its newest message. */
    boolean fromHere;

    /** The rows gathered so far, to be put in order without touching these. */
    Strip copy() {
        Strip copy = new Strip();
        copy.rows.addAll(rows);
        copy.gaps = gaps;
        copy.fromHere = fromHere;
        return copy;
    }

    /** Whether rows lie over each other, which no screen shows: they were not read at one moment. */
    static boolean overlap(List<Seen> rows) {
        for (int at = 1; rows != null && at < rows.size(); at++) {
            Seen above = rows.get(at - 1);
            if (rows.get(at).top < above.top + above.height - 1.0) {
                return true;
            }
        }
        return false;
    }

    final List<Placed> rows = new ArrayList<Placed>();
    /** Added to a row's place on screen to get its place in the chat. */
    double offset;
    List<Seen> last = new ArrayList<Seen>();
    /** Whether a look was taken in yet. */
    boolean begun;
    /** Whether how far the list moved before the look to come is known from the device. */
    boolean sure;
    /** How often a look shared no row with the one before, so that rows may be missing. */
    int gaps;
    /** By how much the list went less far than told, where the rows left no doubt. */
    private final List<Double> falls = new ArrayList<Double>();
    /** How often a row fell on the place of a row that reads otherwise. */
    int clashes;
    /**
     * Parts of messages that could not be kept, because their other end was not seen, and that
     * no whole row explains: something may be missing there. Known after `oldestFirst`.
     */
    int loose;
    /** Rows seen whole that took the room of another one. Known after `oldestFirst`. */
    int crowded;
    /** Where those are, each by how many entries stand before it. */
    final List<Integer> loosePlaces = new ArrayList<Integer>();
    /** Whether the look to come shows just what the last one did: then the list did not move. */
    boolean rests;

    private static boolean same(Seen a, Seen b) {
        if (a.piece != null && b.piece != null) {
            // Parts of a row are the same if they are the same end of it; how much of the row
            // is in view differs from look to look.
            return a.text.equals(b.text) && a.upper == b.upper;
        }
        if (a.piece != null || b.piece != null) {
            return false;
        }
        return a.text.equals(b.text) && Math.abs(a.height - b.height) < 1.0;
    }

    /** Whether two rows are certainly not the same one: they are of another kind, or say something else. */
    private static boolean unlike(Seen a, Seen b) {
        if (a.whole() && b.whole()) {
            return !a.text.equals(b.text);
        }
        if (!a.whole() && !b.whole()) {
            return a.upper != b.upper || a.piece.said != null && b.piece.said != null && !a.piece.said.equals(b.piece.said);
        }
        Seen whole = a.whole() ? a : b;
        Piece part = a.whole() ? b.piece : a.piece;
        return whole.item.kind != Item.MESSAGE || part.said != null && !part.said.equals(whole.item.text);
    }

    /**
     * Whether `part` may be an end of the message `whole` shows as a whole: a row at the edge
     * of the list in one look and clear of it in the next. Where the same thing stands several
     * times in a row (photos of one minute), such a pair is often the only true one two looks
     * have in common.
     */
    private static boolean partOf(Seen whole, Seen part) {
        if (whole.piece != null || part.piece == null || whole.item.kind != Item.MESSAGE
                || !part.text.equals("part of " + whole.item.text)) {
            return false;
        }
        // The upper end shows who sent it, the lower end when.
        if (part.upper) {
            return mayBeOf(part.piece, whole.item);
        }
        return part.piece.time == null || part.piece.time.equals(whole.item.time);
    }

    /** The end of the whole row `whole` that the part `part` shows. */
    private static double end(Seen whole, Seen part) {
        return part.upper ? whole.top : whole.top + whole.height;
    }

    /** The whole rows of `rows` whose words stand there only once, a part of a row counted too. */
    private static java.util.Map<String, Seen> once(List<Seen> rows) {
        java.util.Map<String, Seen> found = new java.util.HashMap<String, Seen>();
        java.util.Set<String> more = new java.util.HashSet<String>();
        for (Seen row : rows) {
            if (found.put(row.text, row) != null) {
                more.add(row.text);
            }
        }
        for (Seen row : rows) {
            if (more.contains(row.text) || !row.whole()) {
                found.remove(row.text);
            }
        }
        return found;
    }

    /**
     * How far the list went by the rows alone, where no distance fits every one of them: a row
     * went away or came between the looks (LINE's sign that it fetches older messages), or
     * changed its height when its picture came, and the rows over and under it went differently
     * far. Rows that read alike are left out. New rows come in at the end the list is moved
     * to, so the row nearest to that end holds, if another one says the same; else the nearest,
     * where the device told of such a distance too.
     */
    private Double agreed(List<Seen> now, double expected) {
        // (136 points were seen on LINE: the height of its sign.)
        double near = 200.0;
        java.util.Map<String, Seen> before = once(last);
        java.util.Map<String, Seen> known = once(now);
        List<Double> ways = new ArrayList<Double>();
        for (Seen fresh : now) {
            Seen old = before.get(fresh.text);
            if (old != null && known.get(fresh.text) == fresh && Math.abs(fresh.top - old.top - expected) <= near) {
                ways.add(expected >= 0.0 ? ways.size() : 0, fresh.top - old.top);
            }
        }
        for (Double way : ways) {
            int say = 0;
            for (Double other : ways) {
                say += Math.abs(way - other) < SAME_PLACE ? 1 : 0;
            }
            if (say >= 2) {
                return way;
            }
        }
        return ways.isEmpty() || !sure ? null : ways.get(0);
    }

    /**
     * How far the list went where Android's word does not hold: LINE puts a card under a message
     * a moment after laying it out, and every row below is pushed down by it; or a photo turns
     * out to be expired and its row falls together (by 451 points on one phone), and every row
     * below moves up. Android tells of neither as scrolling. Asked only where no row went as far
     * as it told. The rows both looks show tell the way, the one most of them agree on: a day or
     * a text with its time is enough, of what may read alike elsewhere two must agree, and of two
     * ways with as much to say for them neither is taken. (The reader may have gone back since,
     * so the told way can be of either sign.)
     */
    private Double pushed(List<Seen> now, double expected) {
        if (!sure) {
            return null;
        }
        List<double[]> ways = new ArrayList<double[]>();
        for (Seen old : last) {
            Seen fresh = again(old, now);
            Double way = fresh == null ? null : way(old, fresh);
            if (way != null && Math.abs(way - expected) > SAME_PLACE) {
                ways.add(new double[] {way, certain(old, fresh) || says(old) ? 2 : 1});
            }
        }
        Double best = null;
        double most = 1;
        boolean tie = false;
        for (double[] way : ways) {
            double say = 0;
            for (double[] other : ways) {
                say += Math.abs(way[0] - other[0]) < SAME_PLACE ? other[1] : 0;
            }
            if (say > most) {
                best = way[0];
                most = say;
                tie = false;
            } else if (best != null && say == most && Math.abs(way[0] - best) >= SAME_PLACE) {
                tie = true;
            }
        }
        return tie ? null : best;
    }

    /** Whether a row seen as a whole in both looks can be no other one: a day, or words with their time. */
    private static boolean certain(Seen old, Seen fresh) {
        return old.whole() && fresh.whole() && old.text.equals(fresh.text)
                && (dayRow(old) || old.item.kind == Item.MESSAGE && !old.item.text.startsWith("["));
    }

    /** Whether what is seen of a message is text enough not to be said again soon. */
    private static boolean says(Seen row) {
        String words = words(row);
        return words != null && words.length() >= 12 && !words.startsWith("[")
                && (!row.whole() || row.item.kind == Item.MESSAGE);
    }


    /**
     * Whether a row that stands once in both looks cannot be where the told distance puts it,
     * and nothing says where it is: its lower end was seen, and now its upper end below that.
     * Or whether one that ought to be well in view by that distance is nowhere to be seen.
     */
    private boolean disagrees(List<Seen> now, double expected) {
        if (hidden(now, expected)) {
            return true;
        }
        for (Seen old : last) {
            Seen fresh = again(old, now);
            if (fresh == null) {
                continue;
            }
            Double way = way(old, fresh);
            if (way != null && (way > expected + 200.0 || way < expected - 200.0 && certain(old, fresh))) {
                return true;
            }
            if (!old.whole() && !old.upper && !fresh.whole() && fresh.upper
                    && old.top + old.height + expected < fresh.top) {
                return true;
            }
        }
        return false;
    }

    /** Whether something of the last look ought to be in view by the told distance, and is not. */
    private boolean hidden(List<Seen> now, double expected) {
        if (!now.isEmpty()) {
            Seen end = now.get(now.size() - 1);
            double from = now.get(0).top + 60.0;
            double to = end.top + end.height - 60.0;
            for (Seen old : last) {
                String words = words(old);
                double at = old.anchor() + expected;
                // (A mark such as [照片] may become another one when the picture comes.)
                // An upper end at the edge that does not show its words yet may be the row.
                if (end.piece != null && end.upper && end.piece.said == null && !media(end.piece.text) && Math.abs(end.top - at) < 200.0) {
                    continue;
                }
                if (old.whole() && old.item.kind == Item.MESSAGE && at > from && at < to && !seenIn(now, old)) {
                    return true;
                }
                if (words != null && !words.startsWith("[") && !(old.piece != null && old.piece.said == null) && !old.upper
                        && at > from && at < to && count(now, words) == 0) {
                    return true;
                }
            }
        }
        if (photoGone(now, expected)) {
            return true;
        }
        // Where the lower end of a message stood no other row can begin.
        for (Seen old : last) {
            for (Seen fresh : now) {
                if (!old.whole() && !old.upper && (fresh.whole() || fresh.upper)
                        && fresh.top > old.top + expected + 200.0 && fresh.top < old.top + old.height + expected - 200.0) {
                    return true;
                }
            }
        }
        // Photos read alike, but not one that is the only one of its minute in both looks. Those
        // sent in one minute may be mistaken for each other: so it is looked at once more, and
        // nothing is moved by it.
        for (Seen old : last) {
            String mark = timed(old);
            Seen again = mark == null || only(last, mark) == null ? null : only(now, mark);
            if (again != null && again.top + again.height > old.top + old.height + expected + 200.0) {
                return true;
            }
        }
        return false;
    }

    /** Whether a row of this look, or a part of one, may be this one. */
    private static boolean seenIn(List<Seen> now, Seen old) {
        for (Seen fresh : now) {
            if (way(old, fresh) != null || !fresh.whole() && !unlike(old, fresh)) {
                return true;
            }
        }
        return false;
    }

    /** Whether a photo (or the like) that ought to stand in this look has none of its minute near its place. */
    private boolean photoGone(List<Seen> now, double expected) {
        if (now.isEmpty()) {
            return false;
        }
        Seen end = now.get(now.size() - 1);
        double from = now.get(0).top + 60.0;
        double to = end.top + end.height - 60.0;
        for (Seen old : last) {
            double top = old.top + expected;
            double low = top + old.height;
            if (!old.whole() || timed(old) == null || top < from || top > to) {
                continue;
            }
            // The row at the lower edge may be it, unless it shows another's name.
            boolean there = end.piece != null && end.upper && end.piece.said == null && Math.abs(end.top - top) < 200.0
                    && (end.piece.sender != Item.NAMED || old.item.sender != Item.NAMED || end.piece.name.equals(old.item.name));
            for (Seen fresh : now) {
                java.time.LocalTime time = timed(fresh) == null ? null : fresh.whole() ? fresh.item.time : fresh.piece.time;
                there = there || old.item.time.equals(time)
                        && (Math.abs(fresh.top + fresh.height - low) < 200.0 || Math.abs(fresh.top - top) < 200.0);
            }
            if (!there) {
                return true;
            }
        }
        return false;
    }

    /** What a message says, whole or in part; null for anything else. */
    private static String words(Seen row) {
        if (row.whole()) {
            return row.item.kind == Item.MESSAGE || row.item.kind == Item.NOTICE ? row.item.text : null;
        }
        return row.piece.said != null ? row.piece.said : row.piece.text;
    }

    /** Whether this is the mark of something known to be no text. */
    private static boolean media(String text) {
        return text.startsWith("[") && !text.equals(Parse.MEDIA_PLACEHOLDER);
    }

    /** The mark of a photo, a video or a sticker with its time, the lower end of its row being in view; else null. */
    private static String timed(Seen row) {
        if (row.whole()) {
            return row.item.kind == Item.MESSAGE && row.item.text.startsWith("[") ? row.item.text + row.item.time : null;
        }
        return !row.upper && row.piece.said == null && row.piece.time != null && row.piece.text.startsWith("[")
                ? row.piece.text + row.piece.time : null;
    }

    /** The one row of this mark and time; null if there is none or another besides. */
    private static Seen only(List<Seen> rows, String mark) {
        Seen found = null;
        for (Seen row : rows) {
            if (mark.equals(timed(row))) {
                if (found != null) {
                    return null;
                }
                found = row;
            }
        }
        return found;
    }

    /**
     * The row of this look that `old` of the last one is, if it stands once in each: as a whole
     * with sender and time, or by its words where a part of it is seen. Null if that cannot be
     * told. (Two people may send each other the same few words day after day.)
     */
    private Seen again(Seen old, List<Seen> now) {
        if (old.whole() && alone(last, old.text) != null) {
            Seen fresh = alone(now, old.text);
            if (fresh != null) {
                return fresh;
            }
        }
        String words = words(old);
        if (words == null || count(last, words) != 1 || count(now, words) != 1) {
            return null;
        }
        for (Seen fresh : now) {
            if (words.equals(words(fresh))) {
                java.time.LocalTime one = timeOf(old);
                java.time.LocalTime two = timeOf(fresh);
                return one == null || two == null || one.equals(two) ? fresh : null;
            }
        }
        return null;
    }

    private static java.time.LocalTime timeOf(Seen row) {
        return row.whole() ? row.item.time : row.piece.time;
    }

    /** The one whole row that reads like this; null if there is none or another besides. */
    private static Seen alone(List<Seen> rows, String text) {
        Seen found = null;
        for (Seen row : rows) {
            if (row.whole() && row.text.equals(text)) {
                if (found != null) {
                    return null;
                }
                found = row;
            }
        }
        return found;
    }

    private static int count(List<Seen> rows, String words) {
        int count = 0;
        for (Seen row : rows) {
            count += words.equals(words(row)) ? 1 : 0;
        }
        return count;
    }

    /** How far a row of the last look went, if this may be the same one; null if it is not. */
    private static Double way(Seen old, Seen fresh) {
        if (old.whole() && fresh.whole()) {
            return alike(old, fresh) ? Double.valueOf(fresh.top - old.top) : null;
        }
        if (same(old, fresh)) {
            return fresh.anchor() - old.anchor();
        }
        if (partOf(old, fresh)) {
            return fresh.anchor() - end(old, fresh);
        }
        return partOf(fresh, old) ? Double.valueOf(end(fresh, old) - old.anchor()) : null;
    }

    /**
     * Where rows of the two looks went differently far (one changed its height, or went away):
     * finds the rows of the last look again in this one, each at most once and in their order,
     * and moves the places of all that is known so that they are true for this look. Gives how
     * far the row nearest to the end the list was moved to went, or null if none is found.
     */
    private Double settle(List<Seen> now, double moved, double told) {
        int n = last.size();
        int m = now.size();
        // A row whose words stand once in each of the two looks is the same one however far
        // the change moved it, though that be more than its own height.
        java.util.Map<String, Seen> before = once(last);
        java.util.Map<String, Seen> after = once(now);
        // The most pairs, and of as many those that went most nearly as far as `moved`.
        double[][] best = new double[n + 1][m + 1];
        for (int i = n - 1; i >= 0; i--) {
            for (int j = m - 1; j >= 0; j--) {
                best[i][j] = Math.max(best[i + 1][j], best[i][j + 1]);
                double worth = worth(last.get(i), now.get(j), moved, told, before, after);
                if (worth > 0.0) {
                    best[i][j] = Math.max(best[i][j], worth + best[i + 1][j + 1]);
                }
            }
        }
        List<Seen[]> pairs = new ArrayList<Seen[]>();
        for (int i = 0, j = 0; i < n && j < m;) {
            double worth = worth(last.get(i), now.get(j), moved, told, before, after);
            if (worth > 0.0 && best[i][j] == worth + best[i + 1][j + 1]) {
                pairs.add(new Seen[] {last.get(i), now.get(j)});
                i += 1;
                j += 1;
            } else if (best[i][j] == best[i + 1][j]) {
                i += 1;
            } else {
                j += 1;
            }
        }
        if (pairs.isEmpty()) {
            return null;
        }
        // The place of the look is `offset - by`: the row at the end the list goes to stays
        // where it was put, and all others are moved to agree with it.
        double by = way(pairs.get(0)[0], pairs.get(0)[1]);
        List<double[]> shifts = new ArrayList<double[]>();
        for (Seen[] pair : pairs) {
            shifts.add(new double[] {pair[0].place.at, way(pair[0], pair[1]) - by});
        }
        Collections.sort(shifts, new Comparator<double[]>() {
            @Override
            public int compare(double[] a, double[] b) {
                return Double.compare(a[0], b[0]);
            }
        });
        for (Placed row : rows) {
            double shift = shifts.get(0)[1];
            for (double[] one : shifts) {
                if (one[0] <= row.at + 0.01) {
                    shift = one[1];
                }
            }
            row.at += shift;
        }
        return by;
    }

    /** Whether a row whose words stand once in each of the two looks went a little less or more far than `moved`. */
    private boolean parted(List<Seen> now, double moved) {
        java.util.Map<String, Seen> before = once(last);
        for (Seen fresh : once(now).values()) {
            Seen old = before.get(fresh.text);
            if (old != null) {
                double off = Math.abs(fresh.top - old.top - moved);
                if (off >= SAME_PLACE && off < 200.0) {
                    return true;
                }
            }
        }
        return false;
    }

    /** Whether this is the upper end of a message that does not show what it says. */
    private static boolean wordless(Seen row) {
        return !row.whole() && row.upper && row.piece.said == null;
    }

    /** What it is worth to take the two for the same row: 0 if they cannot be. */
    private static double worth(Seen old, Seen fresh, double moved, double told,
            java.util.Map<String, Seen> before, java.util.Map<String, Seen> after) {
        Double way = old.place == null ? null : way(old, fresh);
        if (way == null) {
            return 0.0;
        }
        // Where a row came in between them, those over it went as far as `moved`, those under it
        // as far as the device told. Two rows that read alike stand at least the height of
        // one apart.
        // An upper end that shows no words yet may be of any row: it goes with the others.
        double off = Math.abs(way - moved);
        if (!wordless(old) && !wordless(fresh)) {
            off = Math.min(off, Math.abs(way - told));
        }
        boolean alone = before.get(old.text) == old && after.get(fresh.text) == fresh;
        if (alone && certain(old, fresh)) {
            // However far: a photo between them may have fallen together by more than a row.
            return 1.0 - Math.min(off, 10000.0) / 100000.0;
        }
        double most = old.whole() && fresh.whole() && !alone ? Math.min(200.0, Math.min(old.height, fresh.height) * 0.95) : 200.0;
        return off < most ? 1.0 - off / 100000.0 : 0.0;
    }

    /** Whether a row of the last look ought to stand in this one after such a move, and does not. */
    boolean contradicted(List<Seen> now, double moved) {
        double first = Double.POSITIVE_INFINITY;
        double lowest = Double.POSITIVE_INFINITY;
        for (Seen row : now) {
            if (row.whole()) {
                first = Math.min(first, row.top);
                lowest = lowest == Double.POSITIVE_INFINITY ? row.top : Math.max(lowest, row.top);
            }
        }
        return first != Double.POSITIVE_INFINITY && !possible(now, moved, first, lowest);
    }

    /** For the trace: how far each row of the last look is from where it ought to be, and how its height changed. */
    String offsets(List<Seen> now, double moved) {
        StringBuilder out = new StringBuilder();
        for (Seen old : last) {
            if (!old.whole()) {
                continue;
            }
            for (Seen fresh : now) {
                if (fresh.whole() && fresh.text.equals(old.text)) {
                    out.append(Math.round(fresh.top - old.top - moved)).append('/').append(Math.round(fresh.height - old.height)).append(' ');
                }
            }
        }
        return out.toString();
    }

    private boolean possible(List<Seen> now, double moved, double nowFirst, double nowLast) {
        for (Seen old : last) {
            if (!old.whole()) {
                continue;
            }
            double at = old.top + moved;
            // A row that would lie outside the new look says nothing.
            if (at < nowFirst - SAME_PLACE || at > nowLast + SAME_PLACE) {
                continue;
            }
            boolean there = false;
            for (Seen fresh : now) {
                if (same(old, fresh) && Math.abs(fresh.top - at) < SAME_PLACE) {
                    there = true;
                    break;
                }
            }
            if (!there) {
                return false;
            }
        }
        return true;
    }

    /**
     * How far the rows moved down the screen between the last look and this one; null where
     * no row tells. Every pair of rows that read the same proposes a distance. A distance is
     * possible if it lays the two looks over each other without a contradiction. Among the
     * possible ones the one nearest to `expected` wins, since rows that read the same (photos
     * in a row) allow several.
     */
    Double movement(List<Seen> now, double expected) {
        if (rests) {
            return 0.0;
        }
        double nowFirst = Double.POSITIVE_INFINITY;
        double nowLast = Double.POSITIVE_INFINITY;
        boolean any = false;
        for (Seen row : now) {
            if (row.whole()) {
                if (!any) {
                    nowFirst = row.top;
                    any = true;
                }
                nowLast = row.top;
            }
        }
        // What two whole rows say holds (of several distances, the one nearest to what was
        // asked for). Where that is far from what was asked for, a row and its part at the
        // edge may say a distance near it: that one holds if as many pairs of rows say it.
        double near = Math.abs(expected) * 0.2 + 40.0;
        List<double[]> said = new ArrayList<double[]>();
        for (Seen old : last) {
            for (Seen fresh : now) {
                boolean whole = same(old, fresh);
                double moved;
                if (whole) {
                    moved = fresh.anchor() - old.anchor();
                } else if (partOf(old, fresh)) {
                    moved = fresh.anchor() - end(old, fresh);
                } else if (partOf(fresh, old)) {
                    moved = end(fresh, old) - old.anchor();
                } else {
                    continue;
                }
                said.add(new double[] {moved, whole ? 1 : 0});
            }
        }
        Double best = null;
        Double byPart = null;
        for (double[] one : said) {
            if (!possible(now, one[0], nowFirst, nowLast)) {
                continue;
            }
            if (one[1] > 0) {
                if (best == null || Math.abs(one[0] - expected) < Math.abs(best - expected)) {
                    best = one[0];
                }
            } else if (Math.abs(one[0] - expected) <= near
                    && (byPart == null || Math.abs(one[0] - expected) < Math.abs(byPart - expected))) {
                byPart = one[0];
            }
        }
        // Where the device itself told how far the list went, a distance the rows allow and
        // that is the one it told holds, whatever else rows that read alike allow.
        if (sure) {
            for (double[] one : said) {
                if (Math.abs(one[0] - expected) < 2.0 * SAME_PLACE && possible(now, one[0], nowFirst, nowLast)) {
                    return one[0];
                }
            }
        }
        // And one far from what it told is that of two rows that only read alike.
        if (sure && best != null && Math.abs(best - expected) > near + 120.0) {
            best = null;
        }
        if (best == null || byPart == null) {
            return best != null ? best : byPart;
        }
        if (Math.abs(best - expected) <= near) {
            return best;
        }
        return saying(said, byPart) >= saying(said, best) ? byPart : best;
    }

    private static int saying(List<double[]> said, double moved) {
        int count = 0;
        for (double[] one : said) {
            if (Math.abs(one[0] - moved) < SAME_PLACE) {
                count += 1;
            }
        }
        return count;
    }

    /**
     * By how much the place of this look is off, told by rows of it that are known already: the
     * amount most of them agree on. Nothing if none is near where it should be.
     */
    private double correction(List<Seen> now) {
        final double near = 160.0;
        List<double[]> votes = new ArrayList<double[]>();
        for (Seen row : now) {
            if (!row.whole()) {
                continue;
            }
            double at = row.top + offset;
            for (Placed known : rows) {
                if (known.row.all().equals(row.all())
                        && Math.abs(known.height - row.height) < 1.0
                        && Math.abs(known.at - at) < near) {
                    double off = known.at - at;
                    boolean counted = false;
                    for (double[] vote : votes) {
                        if (Math.abs(vote[0] - off) < SAME_PLACE) {
                            vote[1] += 1;
                            counted = true;
                            break;
                        }
                    }
                    if (!counted) {
                        votes.add(new double[] {off, 1});
                    }
                }
            }
        }
        double[] best = null;
        for (double[] vote : votes) {
            // Of amounts with as many votes the smaller one holds, the later one if equal.
            if (best == null || vote[1] > best[1]
                    || (vote[1] == best[1] && Math.abs(vote[0]) <= Math.abs(best[0]))) {
                best = vote;
            }
        }
        return best == null ? 0.0 : best[0];
    }

    private static boolean anyWhole(List<Seen> rows) {
        for (Seen row : rows) {
            if (row.whole()) {
                return true;
            }
        }
        return false;
    }

    /**
     * The rows of the last look found again in this one by their order. What a look shows is one
     * unbroken run of the chat, so if one row is known again, all others both looks show follow
     * from it, and every one of them has to read alike. That holds however far a row between
     * them grew or fell together, and where two people send each other the same few words day
     * after day.
     */
    private static final class Run {
        /** The old row and the new one, from the oldest on. */
        final List<Seen[]> pairs = new ArrayList<Seen[]>();
        /** By how many rows this look is ahead of the last one. */
        int by;
        /** How much there is to say for it. */
        double says;
        /** How far it is from what the device told, by the row nearest to that. */
        double off = Double.POSITIVE_INFINITY;
        /** Several runs fit, or one with little to say for it, and nothing says which it is. */
        boolean open;
        /** The looks share no whole row, as is to be expected of so long a way. */
        boolean none;
        /** And a row cut off in one of them stands just where it was told, or shows how far it went. */
        boolean told;
        /** How far that is, where no whole row is shared. */
        double went;
    }

    /** Whether two whole rows can be the same: a mark such as [照片] may become another when the picture comes. */
    private static boolean alike(Seen a, Seen b) {
        return a.text.equals(b.text) || a.item.kind == Item.MESSAGE && b.item.kind == Item.MESSAGE
                && a.item.text.startsWith("[") && b.item.text.startsWith("[")
                && (a.item.text.equals(Parse.MEDIA_PLACEHOLDER) || b.item.text.equals(Parse.MEDIA_PLACEHOLDER))
                && a.item.time != null && a.item.time.equals(b.item.time) && a.item.sender == b.item.sender;
    }

    /**
     * The run both looks show. Null if no run fits though the looks ought to share rows: then
     * one of them came, went or reads otherwise now.
     */
    private Run run(List<Seen> now, double expected) {
        if (!sure || rests) {
            return null;
        }
        Run run = runOfLast(now, expected);
        if (run == null) {
            run = byPart(now, expected);
        }
        if (run == null || run.open || run.none && !run.told) {
            Run known = runOfKnown(now, expected);
            return known != null && (run == null || !known.open) ? known : run;
        }
        return run;
    }

    /**
     * (After a way back every row in view is known already: one that is not found again there
     * is no reason to believe the told way, by which it would be written twice.)
     *
     * After steps back the list may stand beyond the last look, at rows of earlier ones: photos
     * that fall together carry it further than was asked. Only a run that can stand nowhere
     * else counts here.
     */
    private Run runOfKnown(List<Seen> now, double expected) {
        if (last.isEmpty()) {
            return null;
        }
        double from = Double.POSITIVE_INFINITY;
        double to = Double.NEGATIVE_INFINITY;
        for (Seen row : last) {
            from = Math.min(from, row.place.at - 8000.0);
            to = Math.max(to, row.place.at + 8000.0);
        }
        List<Seen> old = new ArrayList<Seen>();
        for (Placed row : wholeRows(from, to)) {
            // (A photo higher than the list may be known by its two ends only: they are left out.)
            if (!mark(row.row)) {
                old.add(row.row);
            }
        }
        List<Seen> fresh = new ArrayList<Seen>();
        for (Seen row : now) {
            if (row.whole() && !mark(row)) {
                fresh.add(row);
            }
        }
        Run best = null;
        double next = 0;
        for (int by = 1 - old.size(); by < fresh.size(); by++) {
            Run run = fitting(old, fresh, by, 0.0);
            if (run != null && (best == null || run.says > best.says)) {
                next = best == null ? 0 : best.says;
                best = run;
            } else if (run != null) {
                next = Math.max(next, run.says);
            }
        }
        if (best == null || best.says < 4) {
            return null;
        }
        // (Two rows of two minutes may read the same on another day.)
        best.open = !dated(best) || best.says < 6 || next * 2.0 >= best.says;
        // The same few words at the same minutes of another day: that the list was thrown back
        // by screens is believed only where a day is seen.
        Seen low = last.get(last.size() - 1);
        boolean thrown = Math.abs(expected - shift(best)) > 2.0 * (low.top + low.height - last.get(0).top);
        boolean day = false;
        for (Seen[] pair : best.pairs) {
            day |= dayRow(pair[0]);
        }
        best.open |= thrown && !day;
        return best;
    }

    private static boolean mark(Seen row) {
        return row.item.kind == Item.MESSAGE && row.item.text.startsWith("[");
    }

    /** The rows known as a whole between two places, in their order. */
    private List<Placed> wholeRows(double from, double to) {
        List<Placed> known = new ArrayList<Placed>();
        for (Placed row : rows) {
            if (row.row.whole() && row.at > from && row.at < to) {
                known.add(row);
            }
        }
        Collections.sort(known, new Comparator<Placed>() {
            @Override
            public int compare(Placed a, Placed b) {
                return Double.compare(a.at, b.at);
            }
        });
        return known;
    }

    /** The run that takes the row `i` of the one for the row `i + by` of the other; null if they do not read alike. */
    private static Run fitting(List<Seen> old, List<Seen> fresh, int by, double expected) {
        Run run = new Run();
        for (int i = Math.max(0, -by); i < old.size() && i + by < fresh.size(); i++) {
            Seen a = old.get(i);
            Seen b = fresh.get(i + by);
            if (!alike(a, b)) {
                return null;
            }
            run.pairs.add(new Seen[] {a, b});
            run.says += weight(a);
            run.off = Math.min(run.off, Math.abs(b.top - a.top - expected));
        }
        return run;
    }

    private static int weight(Seen row) {
        return dayRow(row) ? 3 : row.item.kind == Item.MESSAGE && !mark(row) ? 2 : 1;
    }

    /** Whether a run can stand nowhere else. (Two rows of two minutes may read the same on another day.) */
    private boolean proved(Run run, double expected) {
        for (Seen[] pair : run.pairs) {
            if (dayRow(pair[0])) {
                return true;
            }
        }
        return dated(run) && run.says >= 6 || fallen(expected - shift(run));
    }

    /** How far the oldest row of a run went. */
    private double shift(Run run) {
        return run.pairs.get(0)[1].top - (run.pairs.get(0)[0].place.at - offset);
    }

    /** Whether the list was seen to go short by just as much before: photos of one size fall together alike. */
    private boolean fallen(double by) {
        for (double fall : falls) {
            if (Math.abs(fall - by) < 2.0 * SAME_PLACE) {
                return true;
            }
        }
        return false;
    }

    private static boolean dayRow(Seen row) {
        return row.item.kind == Item.DATE || row.item.kind == Item.DAY_WITHOUT_YEAR;
    }

    /**
     * By how many rows this look is ahead of the last one, by a row that is cut off in one of
     * them and went just as far as the device told; null if there is none.
     */
    private Integer asTold(List<Seen> now, double expected) {
        for (int i = 0; i < last.size(); i++) {
            for (int j = 0; j < now.size(); j++) {
                Seen old = last.get(i);
                Seen fresh = now.get(j);
                // (Of an upper end the time is not in view: it may be any row that reads alike.)
                boolean timed = (old.whole() || !old.upper && old.piece.time != null)
                        && (fresh.whole() || !fresh.upper && fresh.piece.time != null);
                Double way = timed && !(old.whole() && fresh.whole()) ? way(old, fresh) : null;
                if (way != null && Math.abs(way - expected) < 2.0 * SAME_PLACE) {
                    return j - i;
                }
            }
        }
        return null;
    }

    /** Whether a run holds a day, or words of two different minutes: that stands nowhere else. Those of one minute may. */
    private static boolean dated(Run run) {
        java.time.LocalTime minute = null;
        for (Seen[] pair : run.pairs) {
            Item item = pair[0].item;
            if (dayRow(pair[0]) || minute != null && item.time != null && !minute.equals(item.time)) {
                return true;
            }
            minute = item.time != null ? item.time : minute;
        }
        return false;
    }

    private static int sender(Seen row) {
        return row.whole() ? row.item.sender : row.piece.sender;
    }

    private static java.time.LocalTime time(Seen row) {
        return row.whole() ? row.item.time : row.piece.time;
    }

    /**
     * Whether this look can be `by` rows ahead of the last one. Each look shows one unbroken run
     * of the chat: every row both of them show then has to be the same, whole or in part.
     */
    private boolean inOrder(List<Seen> now, int by) {
        for (int i = Math.max(0, -by); i < last.size() && i + by < now.size(); i++) {
            Seen old = last.get(i);
            Seen fresh = now.get(i + by);
            String a = words(old);
            String b = words(fresh);
            if (a == null || b == null) {
                if (!old.whole() || !fresh.whole() || !old.text.equals(fresh.text)) {
                    return false;
                }
                continue;
            }
            // (The mark of a picture may become another when the picture comes.)
            boolean said = a.equals(b) || a.startsWith("[") && b.startsWith("[");
            boolean sent = sender(old) == sender(fresh) || sender(old) == Item.UNNAMED || sender(fresh) == Item.UNNAMED;
            boolean at = time(old) == null || time(fresh) == null || time(old).equals(time(fresh));
            if (!said || !sent || !at) {
                return false;
            }
        }
        return true;
    }

    /**
     * How far a message went that is cut off in one of the looks, where it is all they share and
     * went less far than told: something between fell together. It is believed if it was off by
     * just what fell together before, or says a lot, and if no other one could be it.
     */
    private Run byPart(List<Seen> now, double expected) {
        if (last.isEmpty() || expected <= 0.0 || asTold(now, expected) != null) {
            return null;
        }
        List<Double> fell = new ArrayList<Double>();
        List<Double> far = new ArrayList<Double>();
        boolean asTold = false;
        Seen low = last.get(last.size() - 1);
        double span = low.top + low.height - last.get(0).top;
        for (Seen old : last) {
            for (Seen fresh : now) {
                String words = words(old);
                if (words == null || words.startsWith("[") || !words.equals(words(fresh))) {
                    continue;
                }
                boolean two = sender(old) != sender(fresh) && sender(old) != Item.UNNAMED && sender(fresh) != Item.UNNAMED;
                if (!two && !old.whole() && !old.upper && !fresh.whole() && fresh.upper) {
                    // The two ends of one message, as high as it has to be if it went as told.
                    double high = old.top + old.height + expected - fresh.top;
                    asTold |= high > Math.max(old.height, fresh.height) - SAME_PLACE;
                }
                if (two || old.whole() && fresh.whole() || unlike(old, fresh)) {
                    continue;
                }
                Double way = way(old, fresh);
                if (way == null || way >= expected + SAME_PLACE || !inOrder(now, now.indexOf(fresh) - last.indexOf(old))) {
                    continue;
                }
                // (Two photos may have fallen at once, but no more than was in view.)
                if (expected - way <= span && fallen(expected - way) || expected - way <= span && fallen((expected - way) / 2.0)) {
                    fell.add(way);
                }
                // (Short ones are said again and again: they say nothing against it.)
                if (words.codePointCount(0, words.length()) >= 40) {
                    far.add(way);
                }
            }
        }
        if (fell.size() != 1 && (asTold || far.size() != 1)) {
            return null;
        }
        Run run = new Run();
        run.none = true;
        run.told = true;
        run.went = fell.size() == 1 ? fell.get(0) : far.get(0);
        return run;
    }

    private Run runOfLast(List<Seen> now, double expected) {
        List<Seen> old = new ArrayList<Seen>();
        List<Seen> fresh = new ArrayList<Seen>();
        for (Seen row : last) {
            if (row.whole()) {
                old.add(row);
            }
        }
        for (Seen row : now) {
            if (row.whole()) {
                fresh.add(row);
            }
        }
        if (old.isEmpty() || fresh.isEmpty()) {
            return null;
        }
        List<Placed> known = wholeRows(old.get(0).place.at - 8000.0, old.get(old.size() - 1).place.at + 8000.0);
        List<Run> runs = new ArrayList<Run>();
        for (int by = 1 - old.size(); by < fresh.size(); by++) {
            Run run = fitting(old, fresh, by, expected);
            // The parts at the edges stand right over and under the whole rows.
            if (run != null) {
                run.by = now.indexOf(run.pairs.get(0)[1]) - last.indexOf(run.pairs.get(0)[0]);
            }
            if (run != null && beside(last, fresh, by) && beside(now, old, -by) && goesOn(run, known, fresh)) {
                runs.add(run);
            }
        }
        // A row over a photo that fell went as told, and those under it did not: where they stand
        // is told by the order.
        Integer told = asTold(now, expected);
        Run best = null;
        for (Run run : runs) {
            if (told != null && run.by == told) {
                return run;
            }
            if (run.off < 2.0 * SAME_PLACE && (best == null || run.says > best.says)) {
                best = run;
            }
        }
        for (Run run : runs) {
            if (best != null && best.off < 2.0 * SAME_PLACE && proved(run, expected) && run.says > 2.0 * best.says) {
                best = run;
            }
        }
        if (best != null) {
            return best;
        }
        // Whether by the told way no whole row is left that both could show.
        boolean far = expected > 0.0
                ? old.get(0).top + expected > fresh.get(fresh.size() - 1).top + SAME_PLACE
                : old.get(old.size() - 1).top + expected < fresh.get(0).top - SAME_PLACE;
        for (Run run : runs) {
            best = best == null || run.says > best.says ? run : best;
        }
        // (One mark or notice that reads like another says nothing against the told way.)
        if (best == null || best.off >= 200.0 && far && (best.says < 2 || told != null)) {
            // A long message of which only a part is left in view shows how far it went itself.
            Run part = told == null ? byPart(now, expected) : null;
            if (part != null) {
                return part;
            }
            Run none = new Run();
            none.none = far;
            none.told = told != null;
            none.went = expected;
            return far ? none : null;
        }
        // Where photos were seen to fall together, the told way is off by all that fell or by
        // nothing: rows of one minute that are a little off are others that only read alike.
        best.open = !proved(best, expected)
                && (!falls.isEmpty() || best.off >= 200.0 && (best.says < 3 || far && best.says < 6));
        for (Run run : runs) {
            best.open |= run != best && run.says * 2.0 >= best.says;
        }
        return best;
    }

    /**
     * Whether a run agrees with the rows earlier looks showed right before and after it, as far
     * as they are known without a hole. Those that do are added to it.
     */
    private static boolean goesOn(Run run, List<Placed> known, List<Seen> fresh) {
        for (int step = -1; step <= 1; step += 2) {
            Seen[] end = run.pairs.get(step < 0 ? 0 : run.pairs.size() - 1);
            int at = known.indexOf(end[0].place);
            for (int j = fresh.indexOf(end[1]) + step; at >= 0 && j >= 0 && j < fresh.size(); j += step) {
                if (at + step < 0 || at + step >= known.size()) {
                    break;
                }
                Placed one = known.get(at);
                Placed next = known.get(at + step);
                Placed upper = step < 0 ? next : one;
                Placed lower = step < 0 ? one : next;
                if (Math.abs(lower.at - upper.at - upper.height) > 40.0) {
                    break;
                }
                if (!alike(next.row, fresh.get(j))) {
                    return false;
                }
                run.pairs.add(step < 0 ? 0 : run.pairs.size(), new Seen[] {next.row, fresh.get(j)});
                run.says += weight(next.row);
                at += step;
            }
        }
        return true;
    }

    /** Whether the cut off rows of `look` may be those that stand next to its whole ones in the other look. */
    private static boolean beside(List<Seen> look, List<Seen> other, int by) {
        int first = 0;
        while (!look.get(first).whole()) {
            first += 1;
        }
        for (int step = -1; step <= 1; step += 2) {
            boolean over = false;
            for (int at = first + step; at >= 0 && at < look.size(); at += step) {
                Seen row = look.get(at);
                Seen next = look.get(at - step);
                // (A day cut off by the edge is not told, so a row may be missing between them.)
                over |= Math.max(row.top, next.top) - Math.min(row.top + row.height, next.top + next.height) > 40.0;
                int place = at - first + by;
                if (!row.whole() && !over && place >= 0 && place < other.size() && unlike(row, other.get(place))) {
                    return false;
                }
            }
        }
        return true;
    }

    /**
     * Lays the known rows as this look shows them. The run is followed on into the rows of
     * earlier looks (after a way back they are in view again). A row that changed its height
     * moves what stands under it. Gives how far the oldest row of the run went.
     */
    private double lay(Run run, List<Seen> now) {
        Placed first = run.pairs.get(0)[0].place;
        List<Placed> known = wholeRows(first.at - 20000.0, first.at + 20000.0);
        List<Seen> fresh = new ArrayList<Seen>();
        for (Seen row : now) {
            if (row.whole()) {
                fresh.add(row);
            }
        }
        java.util.LinkedList<Object[]> pairs = new java.util.LinkedList<Object[]>();
        for (Seen[] pair : run.pairs) {
            if (pairs.isEmpty() || pairs.getLast()[0] != pair[0].place) {
                pairs.add(new Object[] {pair[0].place, pair[1]});
            }
        }
        int i = known.indexOf(first);
        int j = fresh.indexOf(run.pairs.get(0)[1]);
        while (i > 0 && j > 0 && alike(known.get(i - 1).row, fresh.get(j - 1))) {
            i -= 1;
            j -= 1;
            pairs.addFirst(new Object[] {known.get(i), fresh.get(j)});
        }
        i = known.indexOf(pairs.getLast()[0]);
        j = fresh.indexOf(pairs.getLast()[1]);
        while (i + 1 < known.size() && j + 1 < fresh.size() && alike(known.get(i + 1).row, fresh.get(j + 1))) {
            i += 1;
            j += 1;
            pairs.addLast(new Object[] {known.get(i), fresh.get(j)});
        }
        double by = ((Seen) pairs.getFirst()[1]).top - (((Placed) pairs.getFirst()[0]).at - offset);
        List<double[]> shifts = new ArrayList<double[]>();
        for (Object[] pair : pairs) {
            Placed old = (Placed) pair[0];
            Seen row = (Seen) pair[1];
            double shift = row.top + offset - by - old.at;
            shifts.add(new double[] {old.at, shift, shift + row.height - old.height});
        }
        for (Placed row : rows) {
            double shift = 0.0;
            for (double[] one : shifts) {
                if (row.at >= one[0] - 0.01) {
                    shift = row.at <= one[0] + 0.01 ? one[1] : one[2];
                }
            }
            row.at += shift;
        }
        for (Object[] pair : pairs) {
            Seen row = (Seen) pair[1];
            row.place = (Placed) pair[0];
            row.place.height = row.height;
            row.place.now(row);
        }
        // What was cut off at the upper edge goes where its row stands now: a photo between may
        // have fallen together.
        int before = -1;
        int above = -1;
        for (int at = run.pairs.size() - 1; at >= 0; at--) {
            if (last.contains(run.pairs.get(at)[0])) {
                before = last.indexOf(run.pairs.get(at)[0]) - 1;
                above = now.indexOf(run.pairs.get(at)[1]) - 1;
            }
        }
        for (; before >= 0 && above >= 0; before--, above--) {
            Seen part = last.get(before);
            Seen row = now.get(above);
            if (part.whole() || part.upper || !row.whole() || unlike(part, row)) {
                break;
            }
            part.place.at = row.top + row.height - 2.0 * SAME_PLACE + offset - by;
        }
        return by;
    }

    /** How far the rows moved since the last look, if this look can be joined to it. */
    Double joins(List<Seen> now, double expected) {
        if (!begun) {
            return 0.0;
        }
        Run run = run(now, expected);
        if (run != null && run.none) {
            return !run.told && (expected < 0.0 || hidden(now, expected)) ? null : Double.valueOf(run.went);
        }
        if (run != null) {
            return run.open ? null : Double.valueOf(shift(run));
        }
        Double moved = movement(now, expected);
        if (moved == null) {
            moved = agreed(now, expected);
        }
        if (moved == null) {
            moved = pushed(now, expected);
        }
        if (moved != null) {
            return moved;
        }
        // In the middle of a message higher than the list no row is in view as a whole, and
        // nothing can be found again: the list then went as far as the finger did. And where
        // the device itself tells how far the list went, its word holds, unless a row says that
        // it cannot be: then it is better to go back a little and look again.
        if (sure && disagrees(now, expected)) {
            return null;
        }
        return sure || !anyWhole(now) || !anyWhole(last) ? Double.valueOf(expected) : null;
    }

    /**
     * Take in one look. `expected` is how far the list was asked to move since the last one.
     * Returns how far it did move (null if that could not be told) and, in `gained`, how many
     * rows are new.
     */
    int gained;

    Double add(List<Seen> now, double expected) {
        Run run = begun ? run(now, expected) : null;
        if (run != null && run.none && (run.told || expected >= 0.0 && !hidden(now, expected))) {
            offset -= run.went;
            gained = 0;
            put(now);
            last = now;
            return run.went;
        }
        if (run != null && !run.none) {
            // Where nothing told which run it is even after going back, the best one is taken,
            // so that no known row is written anew, and that it is not certain is told.
            gaps += run.open ? 1 : 0;
            double fall = expected - shift(run);
            if (!run.open && dated(run) && fall >= 200.0 && !fallen(fall)) {
                falls.add(fall);
            }
            double by = lay(run, now);
            offset -= by;
            gained = 0;
            put(now);
            last = now;
            return by;
        }
        Double found = begun ? movement(now, expected) : null;
        // A distance that lays the two looks over each other may still leave a row elsewhere
        // that changed its height, where little else is in view.
        if (found != null && !rests && parted(now, found)) {
            found = null;
        }
        boolean unlike = begun && found == null;
        if (unlike) {
            found = agreed(now, expected);
        }
        if (found == null && begun) {
            found = pushed(now, expected);
        }
        Double moved = joins(now, expected);
        if (unlike && moved != null) {
            Double by = settle(now, moved, sure ? expected : moved);
            if (by != null) {
                found = by;
                moved = by;
            }
        }
        begun = true;
        gained = 0;
        // Where the way the list went was only taken from the finger, the place may be off by a
        // little, and rows known already would be taken for new ones. They are looked for near
        // where they should be, and the place is set right by them.
        boolean guessed = moved != null && found == null;
        if (moved != null) {
            offset -= moved;
            if (guessed) {
                offset += correction(now);
            }
        } else {
            // Nothing in common with the last look: put this one clear of everything known, on
            // the side the list was moved to, and remember that rows may be missing.
            gaps += 1;
            if (now.isEmpty()) {
                last = now;
                return null;
            }
            Seen end = now.get(now.size() - 1);
            double span = end.top + end.height - now.get(0).top;
            // (Where the device tells how far, a way back only looks for the last look again.)
            if (expected >= 0.0 || sure) {
                double first = Double.POSITIVE_INFINITY;
                for (Placed row : rows) {
                    first = Math.min(first, row.at);
                }
                offset = first - span - 10000.0 - now.get(0).top;
            } else {
                double lowest = Double.NEGATIVE_INFINITY;
                for (Placed row : rows) {
                    lowest = Math.max(lowest, row.at + row.height);
                }
                offset = lowest + 10000.0 - now.get(0).top;
            }
        }
        put(now);
        last = now;
        return moved;
    }

    /** Puts the rows of a look, whose place is known, to the others. */
    private void put(List<Seen> now) {
        for (Seen row : now) {
            // A lower part is put just above its lower end: after everything above the row and
            // before everything below it, wherever the row begins.
            double at = (row.piece != null && !row.upper ? row.top + row.height - 2.0 * SAME_PLACE : row.top) + offset;
            if (row.place != null) {
                continue;
            }
            int known = -1;
            for (int i = 0; i < rows.size(); i++) {
                if (Math.abs(rows.get(i).at - at) < SAME_PLACE) {
                    known = i;
                    if (!unlike(rows.get(i).row, row)) {
                        break;
                    }
                }
            }
            Placed placed = new Placed();
            placed.at = at;
            placed.height = row.height;
            placed.row = row;
            row.place = placed;
            if (known < 0) {
                rows.add(placed);
                gained += 1;
            } else if (unlike(rows.get(known).row, row)) {
                // Another row stands there: one that has gone since, or a look was put a little
                // wrong. Whichever it is, this row is one more, and is never left out for it.
                clashes += 1;
                rows.add(placed);
                gained += 1;
            } else {
                row.place = rows.get(known);
                // The whole row is worth more than a part of it seen before, and its height now
                // more than the one it had. And of two parts the one that shows more: of the
                // lower end no more may have been in view than a strip without words and time.
                if (row.whole() || !row.place.row.whole() && row.height > row.place.height) {
                    row.place.at = at;
                    row.place.height = row.height;
                    row.place.now(row);
                }
            }
        }
    }

    /** Whether nothing a part shows of its sender speaks against its being of this message. */
    private static boolean mayBeOf(Piece part, Item whole) {
        return part.sender == Item.UNKNOWN || whole.sender == Item.UNKNOWN && part.sender != Item.NAMED
                || part.sender == whole.sender && part.name.equals(whole.name);
    }

    private static boolean sameMessage(Item whole, Item pieced) {
        return whole.text.equals(pieced.text) && whole.time != null && whole.time.equals(pieced.time)
                && (pieced.sender == Item.UNNAMED || pieced.sender == Item.UNKNOWN || whole.sender == Item.UNKNOWN
                        || pieced.sender == whole.sender && pieced.name.equals(whole.name));
    }

    /**
     * Whether a part is of the row seen whole: at the same end of it, and nothing it shows
     * speaks against that. The next row begins a few points under the end of a part, so the
     * place alone would lose a message where the device told a distance a little wrong.
     */
    private static boolean ofIt(Placed whole, Placed part) {
        Piece piece = part.row.piece;
        Item item = whole.row.item;
        if (item.kind != Item.MESSAGE || piece.said != null && !piece.said.equals(item.text)) {
            return false;
        }
        if (part.row.upper) {
            return Math.abs(part.at - whole.at) < Math.min(200.0, whole.height * 0.95)
                    && mayBeOf(piece, item);
        }
        return sameEnd(whole, part) && (piece.time == null || piece.time.equals(item.time));
    }

    /** Whether the lower part of a row ends where the whole row does. */
    private static boolean sameEnd(Placed whole, Placed lower) {
        return Math.abs(whole.at + whole.height - 2.0 * SAME_PLACE - lower.at) < Math.min(200.0, whole.height * 0.95);
    }

    /**
     * The rows in the order of the chat. Messages that were only seen in parts are put together
     * here: the upper part of a row tells who sent it, the lower part when.
     */
    List<Item> oldestFirst() {
        Collections.sort(rows, new Comparator<Placed>() {
            @Override
            public int compare(Placed a, Placed b) {
                return Double.compare(a.at, b.at);
            }
        });
        List<Item> entries = new ArrayList<Item>();
        // Which of the entries were put together from parts.
        List<Integer> pieced = new ArrayList<Integer>();
        List<Placed> places = new ArrayList<Placed>();
        Piece upper = null;
        // The whole row before.
        Placed above = null;
        crowded = 0;
        loosePlaces.clear();
        java.util.Set<String> names = new java.util.HashSet<String>();
        for (Placed placed : rows) {
            Seen row = placed.row;
            if (row.whole() ? row.item.kind == Item.MESSAGE && row.item.sender == Item.NAMED : row.piece.sender == Item.NAMED) {
                names.add(row.whole() ? row.item.name : row.piece.name);
            }
        }
        boolean several = names.size() > 1;
        for (Placed placed : rows) {
            Seen row = placed.row;
            if (row.piece == null) {
                apart(upper != null, entries);
                upper = null;
                // Two rows that take the same room: seen from looks that were not laid quite
                // right. The same thing twice is one row; of two others one is in a wrong
                // place, and nothing says which: that is told.
                if (above != null && above.at + above.height - placed.at > 0.5 * Math.min(above.height, placed.height)) {
                    crowded += 1;
                    if (above.row.text.equals(row.text)) {
                        continue;
                    }
                    apart(true, entries);
                }
                above = placed;
                entries.add(row.item);
                places.add(placed);
                continue;
            }
            // Where rows were seen as a whole: a part that lies in one of them is that row again.
            boolean inside = false;
            for (Placed other : rows) {
                if (other.row.whole() && ofIt(other, placed)) {
                    inside = true;
                    break;
                }
            }
            if (inside) {
                continue;
            }
            if (row.upper) {
                apart(upper != null, entries);
                upper = row.piece;
                continue;
            }
            Piece piece = row.piece;
            // The part right above is the other end of the same message, unless the two show
            // different words: then they are parts of two messages.
            Piece head = upper;
            upper = null;
            if (head != null && (head.said != null && piece.said != null ? !head.said.equals(piece.said)
                    : head.said != null && media(piece.text) || piece.said != null && media(head.text))) {
                apart(true, entries);
                head = null;
            }
            // Without its time a message cannot be kept; the lower part has it.
            if (piece.time == null) {
                apart(true, entries);
                continue;
            }
            Item message;
            if (head != null) {
                String text = head.said != null ? head.said : piece.said != null ? piece.said : head.text;
                // The upper end shows the name; whose a message without one is the side of the
                // time tells, which the lower end shows.
                boolean byTheLower = head.sender != Item.NAMED && piece.sender != Item.UNKNOWN;
                message = Item.message(byTheLower ? piece.sender : head.sender, byTheLower ? piece.name : head.name, text, piece.time);
            } else {
                // Whose name stood at the end that was not seen is not known where several write.
                message = Item.message(several && piece.sender == Item.UNNAMED ? Item.UNKNOWN : piece.sender, piece.name, piece.said != null ? piece.said : piece.text, piece.time);
            }
            pieced.add(entries.size());
            entries.add(message);
            places.add(placed);
        }
        // (Where reading began in the middle of the chat, the row at the lower edge was cut there.)
        apart(upper != null && !fromHere, entries);
        // A part put a little off its place may be of a row that was seen whole as well: that
        // message is there already, right next to it. It has to be that very message: people
        // say the same thing twice, and photos all read alike.
        List<Item> kept = new ArrayList<Item>();
        List<Integer> twiceAt = new ArrayList<Integer>();
        for (int at = 0; at < entries.size(); at++) {
            boolean twice = false;
            if (pieced.contains(at)) {
                int from = Math.max(0, at - 3);
                int to = Math.min(entries.size(), at + 4);
                for (int other = from; other < to; other++) {
                    if (other != at && !pieced.contains(other)
                            && entries.get(other).kind == Item.MESSAGE
                            && sameMessage(entries.get(other), entries.get(at))
                            && sameEnd(places.get(other), places.get(at))) {
                        twice = true;
                    }
                }
            }
            if (twice) {
                twiceAt.add(at);
            } else {
                kept.add(entries.get(at));
            }
        }
        loose = loosePlaces.size();
        for (int i = 0; i < loose; i++) {
            int place = loosePlaces.get(i);
            int gone = 0;
            for (int at : twiceAt) {
                gone += at < place ? 1 : 0;
            }
            loosePlaces.set(i, place - gone);
        }
        return kept;
    }

    private void apart(boolean is, List<Item> before) {
        if (is) {
            loosePlaces.add(before.size());
        }
    }
}
