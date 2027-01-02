package app.glacier.linebackuper;

import java.time.LocalDate;
import java.time.LocalTime;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Random;

/**
 * Tests that run on any Java, without a device: `java -cp <classes> app.glacier.linebackuper.SelfTest.SelfTest`.
 * The first ones are the tests of the command line tool's reader, with the same rows and the
 * same answers; the last ones read made-up chats from a screen that moves as a phone's does.
 */
public final class SelfTest {
    private static int failed;
    private static int passed;

    private static void check(String what, Object got, Object wanted) {
        if (String.valueOf(got).equals(String.valueOf(wanted))) {
            passed += 1;
        } else {
            failed += 1;
            System.out.println("FAILED " + what + ": got " + got + ", wanted " + wanted);
        }
    }

    /** A look at rows of 50 units each, the first at `top`. */
    private static List<Strip.Seen> look(double top, String... texts) {
        List<Strip.Seen> rows = new ArrayList<Strip.Seen>();
        for (int i = 0; i < texts.length; i++) {
            Strip.Seen row = new Strip.Seen();
            row.item = Item.notice(texts[i]);
            row.text = texts[i];
            row.top = top + 50.0 * i;
            row.height = 50.0;
            rows.add(row);
        }
        return rows;
    }

    /** A message of which only one end is in view. */
    private static Strip.Seen message(double top, String text) {
        Strip.Seen row = new Strip.Seen();
        row.item = Item.message(Item.NAMED, "甲", text, LocalTime.of(9, 5));
        row.text = "message " + text;
        row.top = top;
        row.height = 50.0;
        return row;
    }

    private static Strip.Seen part(double top, double height, boolean upper, String text) {
        Strip.Seen row = new Strip.Seen();
        row.text = "part of " + text;
        row.top = top;
        row.height = height;
        row.upper = upper;
        row.piece = new Piece();
        row.piece.said = upper ? text : null;
        row.piece.sender = upper ? Item.NAMED : Item.UNNAMED;
        row.piece.name = upper ? "甲" : "";
        // The lower part shows the preview of a link, not the text.
        row.piece.text = upper ? text : "preview";
        row.piece.time = upper ? null : LocalTime.of(9, 5);
        return row;
    }

    private static List<String> texts(Strip strip) {
        List<String> all = new ArrayList<String>();
        for (Item item : strip.oldestFirst()) {
            all.add(item.kind == Item.MESSAGE ? item.name + ":" + item.text + "@" + item.time : item.text);
        }
        return all;
    }

    private static String added(Strip strip, List<Strip.Seen> now, double expected) {
        Double moved = strip.add(now, expected);
        return moved + " " + strip.gained;
    }

    private static void strips() {
        // A message higher than the list is put together from its parts. A list 300 high that
        // starts at 100. The message is 700 high; below it stands "end".
        Strip strip = new Strip();
        List<Strip.Seen> newest = new ArrayList<Strip.Seen>();
        newest.add(part(100.0, 250.0, false, "long"));
        newest.addAll(look(350.0, "end"));
        strip.add(newest, 0.0);
        check("middle of a long message", added(strip, new ArrayList<Strip.Seen>(), 200.0), "200.0 0");
        check("middle again", added(strip, new ArrayList<Strip.Seen>(), 200.0), "200.0 0");
        List<Strip.Seen> oldest = look(100.0, "start");
        oldest.add(part(150.0, 250.0, true, "long"));
        check("upper end", added(strip, oldest, 200.0), "200.0 2");
        check("no gap", strip.gaps, 0);
        check("put together", texts(strip), "[start, 甲:long@09:05, end]");

        // A part of a row that was seen whole is not a second message.
        strip = new Strip();
        List<Strip.Seen> first = look(100.0, "a");
        first.add(part(150.0, 20.0, true, "b"));
        strip.add(first, 0.0);
        strip.add(look(80.0, "a", "b"), -20.0);
        check("part then whole", texts(strip), "[a, b]");

        // A row goes away between two looks (LINE's sign that it fetches) and the device counts
        // its height as movement: the rows that stayed say how far the list went.
        strip = new Strip();
        strip.add(look(100.0, "sign", "d", "e", "f"), 0.0);
        strip.sure = true;
        check("a row went away", added(strip, look(100.0, "b", "c", "d", "e"), 150.0), "50.0 2");
        check("in order", String.valueOf(texts(strip)).replace("sign, ", ""), "[b, c, d, e, f]");
        check("no gap", strip.gaps, 0);

        // The same, with the message over the vanished row cut by the edge in the first look:
        // seen whole later, it stands where it is then, not where its part was.
        strip = new Strip();
        List<Strip.Seen> cut = new ArrayList<Strip.Seen>();
        cut.add(part(100.0, 20.0, false, "c"));
        cut.addAll(look(120.0, "sign", "d", "e", "f"));
        strip.add(cut, 0.0);
        strip.sure = true;
        List<Strip.Seen> later = look(100.0, "a", "b");
        later.add(message(200.0, "c"));
        later.addAll(look(250.0, "d", "e"));
        added(strip, later, 130.0);
        check("whole where it is", String.valueOf(texts(strip)).replace("sign, ", ""), "[a, b, 甲:c@09:05, d, e, f]");

        // Two rows that read alike, one in each look, say nothing against the device's word.
        strip = new Strip();
        strip.add(look(100.0, "ok", "z"), 0.0);
        strip.sure = true;
        List<Strip.Seen> alike = look(700.0, "ok");
        check("only alike", added(strip, alike, 1000.0), "1000.0 1");
        check("both kept", texts(strip), "[ok, ok, z]");

        // A row put a little off is not written twice; two that read alike are kept as two.
        strip = new Strip();
        strip.add(look(100.0, "x", "same", "same", "y"), 0.0);
        strip.sure = true;
        added(strip, look(500.0, "w", "x", "same"), 380.0);
        check("not twice", texts(strip), "[w, x, same, same, y]");

        // A row of 136 came in between the rows of the last look: those over it went less far
        // than the device told, those under it just as far.
        strip = new Strip();
        strip.add(look(400.0, "c", "d", "e", "f"), 0.0);
        strip.sure = true;
        List<Strip.Seen> parted = look(100.0, "a", "b", "x", "y", "z", "w", "v", "u", "c", "d");
        parted.addAll(look(736.0, "e", "f"));
        added(strip, parted, 236.0);
        check("a row came in between", texts(strip), "[a, b, x, y, z, w, v, u, c, d, e, f]");

        // A row grows between two looks (its picture came): new rows go over the row above it,
        // and those under it are not taken for others.
        strip = new Strip();
        strip.add(look(100.0, "d", "e", "f", "g"), 0.0);
        strip.sure = true;
        List<Strip.Seen> grown = look(100.0, "b", "c", "d", "e", "f");
        grown.get(3).height += 40.0;
        grown.get(4).top += 40.0;
        check("a row grew", added(strip, grown, 140.0), "100.0 2");
        check("in order", texts(strip), "[b, c, d, e, f, g]");

        // Looks at a moving list join into one chat.
        strip = new Strip();
        check("first look", added(strip, look(100.0, "c", "d", "e"), 0.0), "0.0 3");
        check("moved by 100", added(strip, look(100.0, "a", "b", "c"), 90.0), "100.0 2");
        check("did not move", added(strip, look(100.0, "a", "b", "c"), 90.0), "0.0 0");
        check("no gap", strip.gaps, 0);
        check("joined", texts(strip), "[a, b, c, d, e]");

        // Rows that read the same leave the way a guess; from the tree that is not counted.
        strip = new Strip();
        strip.add(look(100.0, "p", "p", "p"), 0.0);
        check("alike", added(strip, look(100.0, "p", "p", "p"), 90.0).split(" ")[0], "100.0");
        check("alike, no gap", strip.gaps, 0);

        // Rows that read the same are told apart by place.
        strip = new Strip();
        strip.add(look(100.0, "photo", "photo", "end"), 0.0);
        check("photos 1", added(strip, look(100.0, "photo", "photo", "photo"), 100.0).split(" ")[1], "2");
        check("photos 2", added(strip, look(100.0, "start", "photo", "photo"), 100.0).split(" ")[1], "2");
        check("photos", texts(strip), "[start, photo, photo, photo, photo, photo, end]");

        // A jump without a common row is counted.
        strip = new Strip();
        strip.add(look(100.0, "x", "y"), 0.0);
        check("jump", added(strip, look(100.0, "a", "b"), 100.0), "null 2");
        check("jump counted", strip.gaps, 1);
        check("jump kept", texts(strip), "[a, b, x, y]");
    }

    private static Strip.Seen part(boolean upper, String said, LocalTime time, double top, double height) {
        Strip.Seen part = new Strip.Seen();
        part.piece = new Piece();
        part.piece.sender = Item.NAMED;
        part.piece.name = "Bob";
        part.piece.said = said;
        part.piece.time = time;
        part.upper = upper;
        part.text = "part of " + (said != null ? said : "");
        part.top = top;
        part.height = height;
        return part;
    }

    /** The lower end of a long message: a strip of it first, all of it next, its upper end last. */
    private static void sliver() {
        Strip strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(part(false, null, null, 271, 65))), 0.0);
        strip.sure = true;
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(part(false, "long", LocalTime.of(15, 35), 271, 1152))), 1087.0);
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(part(true, "long", null, 727, 1342))), 1087.0);
        List<Item> items = strip.oldestFirst();
        check("a message first seen as a strip", items.size() + " " + (items.isEmpty() ? "" : items.get(0).text) + " gaps " + strip.loose, "1 long gaps 0");
    }

    private static Strip.Seen said(String words, int minute, double top, double height) {
        Strip.Seen row = new Strip.Seen();
        row.item = Item.message(Item.NAMED, "Bob", words, LocalTime.of(9, minute));
        row.text = row.item.key();
        row.top = top;
        row.height = height;
        return row;
    }

    /** The card of a link comes under an older message and pushes all below it down, which no scrolling tells. */
    private static void card() {
        Strip strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(part(false, "one", LocalTime.of(9, 5), 271, 61),
                said("two", 6, 350, 377), said("three", 7, 745, 274))), 0.0);
        strip.sure = true;
        List<Strip.Seen> now = new ArrayList<Strip.Seen>(Arrays.asList(said("with a card", 3, 280, 1200), said("one", 5, 1498, 318), part(true, "two", null, 1834, 235)));
        now.get(2).text = "part of two";
        check("pushed down by a card", String.valueOf(strip.add(now, 1090.0)), "1484.0");
        check("nothing twice", texts(strip), "[Bob:with a card@09:03, Bob:one@09:05, Bob:two@09:06, Bob:three@09:07]");
        check("and nothing told", strip.gaps + strip.loose + strip.crowded, 0);
        // A picture that came moves short rows by more than their height besides.
        strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("one", 5, 300, 60), said("picture", 6, 360, 200), said("two", 7, 560, 60),
                said("three", 8, 620, 60), said("two", 9, 680, 60))), 0.0);
        strip.sure = true;
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("with a card", 3, 280, 1184), said("one", 5, 1464, 60), said("picture", 6, 1524, 268),
                said("two", 7, 1792, 60), said("three", 8, 1852, 60), said("two", 9, 1912, 60))), 700.0);
        check("a card and a picture at once", texts(strip), "[Bob:with a card@09:03, Bob:one@09:05, Bob:picture@09:06, Bob:two@09:07, Bob:three@09:08, Bob:two@09:09]");
        check("nothing told of it", strip.gaps + strip.loose + strip.crowded, 0);
        // Only marks that read alike say it: not believed.
        strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("[照片]", 5, 300, 319), said("two", 6, 640, 377))), 0.0);
        strip.sure = true;
        check("one mark is no proof", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("a", 3, 280, 1400), said("[照片]", 5, 1700, 319))), 900.0)), "null");
        // What ought to be well in view is nowhere: pushed out of it.
        strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("one", 5, 300, 319), said("two", 6, 640, 377))), 0.0);
        strip.sure = true;
        check("a row that is not there", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("a", 3, 280, 1700))), 900.0)), "null");
        check("it may be the end at the edge", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("a", 3, 280, 900), part(true, null, null, 1204, 300))), 900.0)), "900.0");
        check("beyond the edge says nothing", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("a", 3, 280, 900))), 900.0)), "900.0");
        // The end of a video at the edge is not that text.
        Strip.Seen video = part(true, null, null, 1204, 300);
        video.piece.text = "[影片]";
        check("a video is not that row", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("a", 3, 280, 900), video)), 900.0)), "null");
        // A photo is told from others by its minute: this one stands far lower than the list went.
        strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("[照片]", 5, 300, 319), said("[照片]", 7, 640, 377))), 0.0);
        strip.sure = true;
        check("a photo known by its minute", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("long", 5, 280, 1100), said("[照片]", 5, 1700, 319))), 900.0)), "null");
        // Two photos of a minute, and where the last of them ought to be stands a text.
        strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("[照片]", 55, 699, 319), said("[照片]", 55, 1036, 269), said("short", 56, 1323, 138))), 0.0);
        strip.sure = true;
        Strip.Seen photo = part(true, null, null, 1859, 210);
        photo.piece.text = "[照片]";
        photo.piece.sender = Item.NAMED;
        photo.piece.name = "somebody else";
        check("a text where a photo ought to be", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("long", 54, 271, 1071), said("[照片]", 55, 1360, 319), said("words", 55, 1697, 144), photo)), 1028.0)), "null");
        // No row begins where the lower end of a long message ought to be.
        strip = new Strip();
        Strip.Seen low1 = part(false, null, null, 271, 940);
        low1.piece.time = LocalTime.of(9, 31);
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(low1, said("after it", 31, 1229, 554))), 0.0);
        strip.sure = true;
        check("a row where another one is", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("before", 30, 480, 1138), said("another", 30, 1636, 433))), 1022.0)), "null");
        check("a row where it may be", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("before", 30, 480, 800), said("another", 30, 1300, 769))), 1022.0)), "1022.0");
        // After a look was refused the reader goes back, and what was pushed stays pushed.
        strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("[照片]", 3, 427, 380), said("[照片]", 7, 825, 380), said("[照片]", 8, 1223, 380), said("[照片]", 17, 1621, 319))), 0.0);
        strip.sure = true;
        check("pushed and gone back", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("[照片]", 3, 567, 380), said("[照片]", 7, 965, 380), said("[照片]", 8, 1363, 380))), -369.0)), "140.0");
        // And what joins nothing even so is older than all that is known, not newer.
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("elsewhere", 1, 300, 400), said("too", 2, 900, 800))), -369.0);
        check("a gap on the way back", texts(strip).get(0) + strip.gaps, "Bob:elsewhere@09:011");
        // Two photos not loaded yet, each at the lower edge of its look, move nothing that is placed.
        strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("four", 53, 400, 354), said("[照片]", 53, 772, 269), said("[照片]", 54, 1059, 120), said("newest", 55, 1200, 88))), 0.0);
        strip.sure = true;
        Strip.Seen seen = part(false, null, null, 271, 268);
        seen.piece.text = "[照片]";
        seen.piece.time = LocalTime.of(9, 27);
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(seen, said("one", 33, 557, 319), said("two", 33, 894, 88), said("three", 52, 1000, 382),
                said("four", 53, 1400, 354), said("[照片]", 53, 1772, 269), part(true, null, null, 2059, 10))), 1000.0);
        double before = strip.rows.get(3).at - strip.rows.get(0).at;
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("zero", 4, 989, 205), said("[照片]", 27, 1212, 319), said("one", 33, 1549, 319), said("two", 33, 1886, 88), part(true, null, null, 1992, 77))), 82.0);
        check("ends that show nothing move no row", String.valueOf(strip.rows.get(3).at - strip.rows.get(0).at - before), "0.0");
        // The upper end of a video and the lower end of a text are no message; whose the text is nobody knows.
        strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(said("one", 1, 300, 60), said("two", 2, 400, 60), video)), 0.0);
        strip.rows.get(0).row.item.name = "Ann";
        Strip.Seen low = part(false, "long", LocalTime.of(9, 3), 2000, 300);
        low.piece.sender = Item.UNNAMED;
        low.piece.name = "";
        Strip.Placed placed = new Strip.Placed();
        placed.at = 3000;
        placed.height = low.height;
        placed.row = low;
        strip.rows.add(placed);
        check("ends of two messages", texts(strip) + " " + strip.loose, "[Ann:one@09:01, Bob:two@09:02, :long@09:03] 1");
        check("whose it is", strip.oldestFirst().get(2).sender, Item.UNKNOWN);
        // Its lower end was seen, and now its upper end stands below where that would be.
        strip = new Strip();
        strip.add(new ArrayList<Strip.Seen>(Arrays.asList(part(false, "long", LocalTime.of(9, 5), 271, 198), said("two", 6, 487, 269))), 0.0);
        strip.sure = true;
        check("an end that cannot be there", String.valueOf(strip.joins(new ArrayList<Strip.Seen>(Arrays.asList(said("older", 3, 280, 1500), part(true, "long", null, 1830, 239))), 1152.0)), "null");
    }

    /** A run that breaks on the way leaves what it read, says so, and was handing it on before. */
    private static void cutOff() throws Exception {
        LocalDate today = LocalDate.of(2026, 12, 27);
        FakeChat whole = new FakeChat(7, 200, true, false);
        Transcript all = new Reader(whole, today, 0).read();
        List<String> truth = new ArrayList<String>();
        for (Transcript.Line line : whole.truth) {
            truth.add(key(line));
        }
        check("the beginning", all.ended, "BEGINNING");
        Reader reader = new Reader(new FakeChat(7, 200, true, false), today, 0);
        reader.mostLines = 60;
        Transcript some = reader.read();
        check("so many lines and no more", some.ended + " " + (some.lines.size() >= 60 - 17 && some.lines.size() < 75), "LINES true");
        check("and the JSON", some.json().contains("\"ended\": \"lines\",\n  \"read_back_to\": \"" + some.lines.get(0).date + "\""), true);
        check("lines a phone can bear", Reader.linesFor(512) + " " + Reader.linesFor(256) + " " + Reader.linesFor(0) + " " + Reader.linesFor(128), "3600 1400 3000 300");
        // Only from a day on: that day as a whole and nothing older.
        LocalDate asked = whole.truth.get(whole.truth.size() / 2).date;
        reader = new Reader(new FakeChat(7, 200, true, false), today, 0);
        reader.since = asked;
        Transcript recent = reader.read();
        List<String> wanted = new ArrayList<String>();
        for (Transcript.Line line : whole.truth) {
            if (!line.date.isBefore(asked)) {
                wanted.add(key(line));
            }
        }
        List<String> given = new ArrayList<String>();
        for (Transcript.Line line : recent.lines) {
            given.add(key(line));
        }
        check("since a day", given.equals(wanted) + " " + recent.ended + " " + recent.gaps + " " + recent.reachedStart, "true SINCE 0 false");
        check("since a day in the JSON", recent.json().contains("\"ended\": \"since\""), true);
        reader = new Reader(new FakeChat(7, 200, true, false), today, 0);
        reader.since = whole.truth.get(0).date;
        Transcript first = reader.read();
        check("since the first day", first.lines.size() + " " + first.ended, truth.size() + " BEGINNING");
        reader = new Reader(new FakeChat(7, 200, true, false), today, 0);
        reader.since = LocalDate.of(2027, 1, 1);
        Transcript none = reader.read();
        check("since a day to come", none.lines.size() + " " + none.ended, "0 SINCE");
        // The time allowed: what was read by then.
        reader = new Reader(new FakeChat(7, 200, true, false), today, 1);
        reader.stepPart = 0.1;
        Transcript timed = reader.read();
        check("the time allowed", timed.ended + " " + (timed.lines.size() < truth.size()), "TIME true");
        FakeChat breaks = new FakeChat(7, 200, true, false);
        breaks.breaksAt = whole.looks / 2;
        reader = new Reader(breaks, today, 0);
        Transcript part = reader.read();
        check("a run that broke tells it", reader.failed != null && part.gaps == 1 && !part.reachedStart, true);
        boolean end = part.lines.size() > 20;
        for (int at = 1; at <= part.lines.size() - 3 && end; at++) {
            end = key(part.lines.get(part.lines.size() - at)).equals(key(whole.truth.get(whole.truth.size() - at)));
        }
        check("and keeps what was read", end, true);
    }

    private static void keptLooks() {
        Strip.Seen row = new Strip.Seen();
        row.item = Item.message(Item.NAMED, "Bob\tB", "one\ntwo \\n three", LocalTime.of(9, 5));
        row.text = row.item.key();
        row.top = 271.0;
        row.height = 133.0;
        check("a kept look", Looks.row(row.line()).line() + Looks.row(row.line()).all(), row.line() + row.all());
        Strip.Seen part = new Strip.Seen();
        part.piece = new Piece();
        part.piece.said = "\\0";
        part.upper = true;
        part.text = "part of \\0";
        check("a kept part", Looks.row(part.line()).line() + Looks.row(part.line()).all(), part.line() + part.all());
    }

    private static void lines() {
        // A phone leaves out years and names.
        List<Item> items = new ArrayList<Item>(Arrays.asList(
                Item.dayWithoutYear(12, 30),
                Item.message(Item.NAMED, "Bob", "one", LocalTime.of(9, 0)),
                Item.message(Item.UNNAMED, "", "two", LocalTime.of(10, 0)),
                Item.dayWithoutYear(1, 2),
                Item.message(Item.ME, "", "three", LocalTime.of(11, 0)),
                Item.message(Item.UNNAMED, "", "four", LocalTime.of(12, 0))));
        StringBuilder got = new StringBuilder();
        for (Transcript.Line line : Transcript.toLines(items, LocalDate.of(2026, 1, 5), "Carol")) {
            got.append(line.date).append(' ').append(line.sender).append(';');
        }
        check("years and names", got, "2025-12-30 Bob;2025-12-30 Bob;2026-01-02 ;2026-01-02 null;");
        // Where nobody of another name wrote, the chat is named after the other person.
        check("a chat between two", Transcript.toLines(new ArrayList<Item>(Arrays.asList(Item.date(LocalDate.of(2026, 1, 2)),
                Item.message(Item.UNNAMED, "", "hi", LocalTime.of(9, 0)))), LocalDate.of(2026, 1, 5), "Carol").get(0).sender, "Carol");

        // Rows become dated lines: what stands before any divider is left out, a notice has
        // no time.
        items = new ArrayList<Item>(Arrays.asList(
                Item.message(Item.NAMED, "Alice", "before any divider", LocalTime.of(13, 0)),
                Item.date(LocalDate.of(2026, 12, 27)),
                Item.message(Item.NAMED, "Alice", "hi", LocalTime.of(9, 5)),
                Item.notice("Alice unsent a message"),
                Item.message(Item.ME, "", "mine", LocalTime.of(9, 6))));
        List<Transcript.Line> lines = Transcript.toLines(items, LocalDate.of(2026, 12, 27), "Alice");
        check("dated lines", lines.size(), 3);
        check("notice time", lines.get(1).time + " " + lines.get(1).sender, "null null");
        check("own", lines.get(2).sender, "");

        check("clock", Parse.clock("9:41\u202fPM"), "21:41");
        check("clock zh", Parse.clock("下午 9:41"), "21:41");
        check("clock noon", Parse.clock("上午 12:05"), "00:05");
        check("clock 24", Parse.clock("21:41"), "21:41");
        check("no clock", Parse.clock("21:41 or so"), "null");
        check("day", Parse.day("Thu, Dec 24", LocalDate.of(2026, 12, 27)).key(), "day 12/24");
        check("day zh", Parse.day("12月24日(四)", LocalDate.of(2026, 12, 27)).key(), "day 12/24");
        check("day full", Parse.day("2026年12月24日(四)", LocalDate.of(2026, 12, 27)).key(), "day 2026-12-24");
        check("day th", Parse.day("อา. 27 ธ.ค.", LocalDate.of(2026, 12, 31)).key(), "day 12/27");
        check("day th full", Parse.day("ส. 7 มี.ค. 2569", LocalDate.of(2026, 12, 31)).key(), "day 2026-03-07");
        check("day first", Parse.day("Thu, 24 Dec 2025", LocalDate.of(2026, 12, 31)).key(), "day 2025-12-24");
        check("no day", Parse.day("xyz 24", LocalDate.of(2026, 12, 31)), "null");
        check("clock th", Parse.clock("13:46 น."), "13:46");
        check("yesterday", Parse.day("昨天", LocalDate.of(2026, 12, 27)).key(), "day 2026-12-26");
        check("today", Parse.day("Today", LocalDate.of(2026, 12, 27)).key(), "day 2026-12-27");
        check("no day", Parse.day("Bob joined the chat.", LocalDate.of(2026, 12, 27)), "null");

        Transcript transcript = new Transcript();
        transcript.title = "a \"b\"";
        transcript.lines.addAll(lines);
        check("json", transcript.json().contains("\"title\": \"a \\\"b\\\"\"") && transcript.json().contains("\"sender\": \"\""), true);
        // A notice has no time.
        check("json without a time", transcript.json().contains("\"date\": \"2026-12-27\",\n      \"text\": \"Alice unsent a message\""), true);
    }

    private static String node(String id, String cls, String text, String bounds, String inner) {
        return "<node text=\"" + text + "\" resource-id=\"jp.naver.line.android:id/" + id
                + "\" class=\"android.widget." + cls + "\" content-desc=\"\" bounds=\"" + bounds + "\">" + inner + "</node>";
    }

    /** A message of small pictures alone says their names, one of several photos that it is photos. */
    private static void smallPictures() {
        String[][] all = {{"(smile)(heart (red))", "(smile)(heart (red))"},
                {"回覆Bob的訊息。Bob的原始訊息：(no)。回覆訊息：(smile)(heart)。", "(smile)(heart)"},
                {"something else", Parse.MEDIA_PLACEHOLDER}, {null, "[照片（多張）]"}};
        for (String[] one : all) {
            String inner = one[0] == null ? node("chathistory_row_msg_grid_image_root", "FrameLayout", "", "[114,400][600,560]", "")
                    : node("chat_ui_row_first_sticon_image", "ImageView", "", "[114,400][270,560]", "").replace("content-desc=\"\"", "content-desc=\"" + one[0] + "\"");
            Node row = XmlDump.parse("<hierarchy>" + messageRow(400, node("chat_ui_row_message_layout", "FrameLayout", "", "[114,400][600,560]", inner)
                    + node("chat_ui_row_timestamp", "TextView", "9:41\u202fPM", "[620,520][720,560]", "")) + "</hierarchy>");
            check("small pictures", Phone.entries(row, LocalDate.of(2026, 12, 27)).get(0).item.text, one[1]);
        }
    }

    /** Whose a message without a name is: by the read mark, the side of the time, then the nearer side. */
    private static void sides() {
        String[][] all = {
                {"read, whatever its width", "0", "[60,440][1060,760]", "[60,770][200,800]", "Read"},
                {"wide, the time before it", "0", "[230,440][1060,760]", "[90,720][220,760]", ""},
                {"wide, the time after it", "2", "[30,440][850,760]", "[860,720][990,760]", ""},
                {"no time beside it, nearer the left", "2", "[114,440][800,560]", "", ""},
                {"no time beside it, nearer the right", "0", "[400,440][1060,560]", "", ""},
                {"in the middle", "3", "[100,440][980,560]", "", ""},
                {"no bubble", "3", "", "[860,720][990,760]", ""}};
        for (String[] one : all) {
            String parts = (one[2].isEmpty() ? "" : node("chat_ui_row_message_layout", "FrameLayout", "", one[2],
                            node("chat_ui_message_text", "TextView", "hi", one[2], "")))
                    + (one[3].isEmpty() ? "" : node("chat_ui_row_timestamp", "TextView", "9:41\u202fPM", one[3], ""))
                    + (one[4].isEmpty() ? "" : node("chat_ui_row_read_count", "TextView", one[4], "[60,740][200,765]", ""));
            Node row = XmlDump.parse("<hierarchy>" + messageRow(400, parts) + "</hierarchy>");
            Phone.Found found = Phone.entries(row, LocalDate.of(2026, 12, 27)).get(0);
            check(one[0], found.piece.sender, Integer.parseInt(one[1]));
        }
        // A wide card on a tablet, beside the list of chats, with its time under it.
        String card = "[800,100][1600,220]";
        Node wide = XmlDump.parse("<hierarchy>" + node("", "FrameLayout", "", card, node("chat_ui_row_swipeable_framelayout", "FrameLayout", "", card,
                node("chat_ui_row_message_layout", "FrameLayout", "", "[886,100][1500,180]", "")
                        + node("chat_ui_row_timestamp", "TextView", "9:41\u202fPM", "[886,185][980,215]", ""))) + "</hierarchy>");
        check("a wide card on a tablet", Phone.entries(wide, LocalDate.of(2026, 12, 27)).get(0).piece.sender, Item.UNNAMED);
        Transcript told = new Transcript();
        told.title = "Book club";
        told.lines.addAll(Transcript.toLines(new ArrayList<Item>(Arrays.asList(Item.date(LocalDate.of(2026, 1, 2)),
                Item.message(Item.UNKNOWN, "", "hi", LocalTime.of(9, 0)), Item.notice("以下為尚未閱讀的訊息"),
                Item.notice("Unread messages below"), Item.notice("a notice"))), LocalDate.of(2026, 1, 5), "Book club"));
        check("the line over the unread messages is left out", told.lines.size(), 2);
        check("nobody known in the JSON", told.json().split("\"sender\": null", -1).length, 2);
    }

    private static String messageRow(int top, String parts) {
        String bounds = "[0," + top + "][1080," + (top + 200) + "]";
        return node("", "FrameLayout", "", bounds, node("chat_ui_row_swipeable_framelayout", "FrameLayout", "", bounds, parts));
    }

    /** A chat screen is taken apart by the names of its elements. */
    private static void phone() {
        String day = node("chat_ui_row_date_indicator", "FrameLayout", "", "[0,300][1080,380]",
                node("chat_ui_date_indicator_text", "TextView", "Thu, Dec 24", "[400,310][700,370]", ""));
        String theirs = node("chat_ui_row_thumbnail", "ImageView", "", "[20,400][100,480]", "")
                + node("chat_ui_row_sender", "TextView", "Alice", "[116,400][300,440]", "")
                + node("chat_ui_row_message_layout", "FrameLayout", "", "[114,440][800,560]",
                        node("chat_ui_message_text", "TextView", "see you, at eight", "[114,440][800,560]", ""))
                + node("chat_ui_row_timestamp", "TextView", "9:41\u202fPM", "[850,520][950,560]", "");
        String mine = node("chat_ui_row_read_count", "TextView", "Read", "[300,640][380,670]", "")
                + node("chat_ui_row_timestamp", "TextView", "9:42\u202fPM", "[300,670][400,700]", "")
                + node("chat_ui_row_message_layout", "FrameLayout", "", "[420,600][1060,760]",
                        node("chat_ui_row_sticker_view", "ImageView", "", "[420,600][1060,760]", ""));
        String joined = node("chat_ui_row_system_msg_layout", "FrameLayout", "", "[300,800][700,880]",
                node("chat_ui_row_system_msg_text", "TextView", "Bob joined the chat.", "[300,800][700,880]", ""));
        String list = node(Phone.MESSAGE_LIST, "RecyclerView", "", "[0,270][1080,2200]",
                node("", "FrameLayout", "", "[0,300][1080,600]", day + messageRow(400, theirs))
                        + messageRow(600, mine) + messageRow(800, joined));
        String title = node(Phone.CHAT_TITLE, "TextView", "Book club", "[180,160][650,230]", "");
        Node root = XmlDump.parse("<hierarchy>" + node("", "FrameLayout", "", "[0,0][1080,2400]", title + list) + "</hierarchy>");
        check("title", root.named(Phone.CHAT_TITLE).text, "Book club");
        StringBuilder got = new StringBuilder();
        for (Node row : root.named(Phone.MESSAGE_LIST).children) {
            for (Phone.Found found : Phone.entries(row, LocalDate.of(2026, 12, 27))) {
                got.append(found.item.key()).append('|');
            }
        }
        check("a chat screen", got, "day 12/24|message 1 <Alice> 21:41 see you, at eight|message 0 <> 21:42 [貼圖]|notice Bob joined the chat.|");
    }

    /** A made-up chat on a screen that moves as a phone's does. */
    private static final class FakeChat implements Reader.Screen {
        static final double TOP = 270.0;
        static double HEIGHT = 1930.0;
        final List<String> rows = new ArrayList<String>();
        final List<Double> heights = new ArrayList<Double>();
        final List<Transcript.Line> truth = new ArrayList<Transcript.Line>();
        final Random random;
        /** Whether the device tells how far the list went. */
        final boolean tells;
        double total;
        /** How far the top of the chat stands over the top of the list. */
        double position;
        double went;
        int looks;

        /**
         * Whether the list does what LINE's was seen to do on a phone: rows change their height
         * while others come into view, the distance it tells is off by the height of a sign that
         * went, and people say the same thing twice within a minute.
         */
        final boolean lively;
        /** How often in a hundred a look finds the rows over some place where they were before. */
        int torn;
        /** For how many looks more they stay there. */
        private int tornFor;
        private int tornFrom;
        private double tornBy;

        /** Up to this message days are worded in a way nobody knows. */
        static int strangeUntil;

        FakeChat(long seed, int messages, boolean tells, boolean lively) {
            random = new Random(seed);
            this.tells = tells;
            this.lively = lively;
            String lastText = "";
            LocalDate day = LocalDate.of(2026, 3, 1);
            int minute = 8 * 60;
            for (int at = 0; at < messages; at++) {
                if (at % 17 == 0) {
                    day = day.plusDays(1);
                    minute = 8 * 60;
                    add(80, node("chat_ui_row_date_indicator", "FrameLayout", "", "[0,%d][1080,%d]",
                            node("chat_ui_date_indicator_text", "TextView", (at < strangeUntil ? "xyz " + at : day.getMonthValue() + "月" + day.getDayOfMonth() + "日(一)"), "[400,%d][700,%d]", "")));
                }
                boolean again = lively && at % 17 > 1 && random.nextInt(8) == 0;
                minute += again ? 0 : random.nextInt(3);
                String time = (minute / 60 >= 12 ? "下午 " : "上午 ") + ((minute / 60 + 11) % 12 + 1) + ":" + String.format("%02d", minute % 60);
                Transcript.Line line = new Transcript.Line();
                line.date = day;
                line.time = String.format("%02d:%02d", minute / 60, minute % 60);
                int kind = random.nextInt(10);
                boolean own = random.nextInt(3) == 0;
                // Mostly rows a part of a screen high; photos that read alike, several in a row;
                // now and then a message higher than the list.
                double height = kind < 6 ? 120 + random.nextInt(300) : kind < 9 ? 600 : HEIGHT + 400 + random.nextInt(900);
                String body;
                if (kind >= 6 && kind < 9) {
                    line.text = "[照片]";
                    body = node("chat_ui_row_message_layout", "FrameLayout", "", own ? "[420,%d][1060,%d]" : "[114,%d][800,%d]",
                            node("chat_ui_row_image", "ImageView", "", "[114,%d][800,%d]", ""));
                } else {
                    line.text = again && !lastText.isEmpty() ? lastText : "message " + at + (kind == 9 ? " that goes on and on" : "");
                    lastText = line.text;
                    body = node("chat_ui_row_message_layout", "FrameLayout", "", own ? "[420,%d][1060,%d]" : "[114,%d][800,%d]",
                            node("chat_ui_message_text", "TextView", line.text, "[114,%d][800,%d]", ""));
                }
                String name = "sender " + (at / 5 % 3);
                line.sender = own ? "" : name;
                String head = own ? "" : node("chat_ui_row_thumbnail", "ImageView", "", "[20,%d][100,T+80]", "")
                        + node("chat_ui_row_sender", "TextView", name, "[116,%d][300,T+40]", "");
                String stamp = node("chat_ui_row_timestamp", "TextView", time, "[850,B-40][950,%d]", "");
                add(height, node("", "FrameLayout", "", "[0,%d][1080,%d]",
                        node("chat_ui_row_swipeable_framelayout", "FrameLayout", "", "[0,%d][1080,%d]", head + body + stamp)));
                truth.add(line);
                if (at % 23 == 5) {
                    add(70, node("", "FrameLayout", "", "[0,%d][1080,%d]",
                            node("chat_ui_row_swipeable_framelayout", "FrameLayout", "", "[0,%d][1080,%d]",
                                    node("chat_ui_row_system_msg_text", "TextView", "notice " + at, "[300,%d][700,%d]", ""))));
                    Transcript.Line notice = new Transcript.Line();
                    notice.date = day;
                    // (It shows none.)
                    notice.text = "notice " + at;
                    truth.add(notice);
                }
            }
            // Opened somewhere in the middle, as a chat with unread messages is.
            position = Math.max(0, total - HEIGHT) * 0.6;
        }

        /** Rows of photos that are expired: laid out as high as a photo, then they fall together. */
        final java.util.Set<Integer> expired = new java.util.HashSet<Integer>();
        static final double FALLS = 451.0;
        /** Those standing in view as they are now, and one that falls only after the next look. */
        private final java.util.Set<Integer> fallen = new java.util.HashSet<Integer>();
        private final java.util.Set<Integer> falling = new java.util.HashSet<Integer>();

        /** Two people who answer each other with the same two texts day after day, photos between. */
        FakeChat(long seed, int days, boolean longOnes) {
            random = new Random(seed);
            tells = true;
            lively = false;
            LocalDate day = LocalDate.of(2026, 2, 1);
            for (int at = 0; at < days; at++) {
                day = day.plusDays(1 + (random.nextInt(6) == 0 ? 1 : 0));
                add(97, node("chat_ui_row_date_indicator", "FrameLayout", "", "[0,%d][1080,%d]",
                        node("chat_ui_date_indicator_text", "TextView", day.getMonthValue() + "月" + day.getDayOfMonth() + "日(一)", "[400,%d][700,%d]", "")));
                int minute = random.nextInt(2) == 0 ? 7 * 60 + 40 + random.nextInt(8) : 22 * 60 + random.nextInt(50);
                for (int pairs = 1 + random.nextInt(3); pairs > 0; pairs--) {
                    if (random.nextInt(2) == 0) {
                        say(day, minute, random.nextInt(4) == 0, null);
                    }
                    if (longOnes && random.nextInt(4) == 0) {
                        // Higher than what is left of the list beside a photo: often cut in two.
                        say(day, minute, random.nextInt(2) == 0, LONG[random.nextInt(3)], 200 + random.nextInt(5) * 110);
                    }
                    say(day, minute, false, "tell me when done");
                    minute += random.nextInt(3) == 0 ? 0 : random.nextInt(4);
                    say(day, minute, true, "done now");
                    minute += random.nextInt(3) == 0 ? 0 : 1 + random.nextInt(20);
                }
            }
            position = Math.max(0, total - HEIGHT);
        }

        static final String[] LONG = {
            "the first of the long ones, which takes several lines on a phone",
            "another long one, which is said more than once in a year as well",
            "and a third, so that two of them can stand near each other",
        };

        private void say(LocalDate day, int minute, boolean own, String text) {
            say(day, minute, own, text, 106);
        }

        private void say(LocalDate day, int minute, boolean own, String text, int height) {
            Transcript.Line line = new Transcript.Line();
            line.date = day;
            line.time = String.format("%02d:%02d", minute / 60, minute % 60);
            line.sender = own ? "" : "sender 1";
            line.text = text == null ? "[照片]" : text;
            truth.add(line);
            String body = node("chat_ui_row_message_layout", "FrameLayout", "", own ? "[420,%d][1060,%d]" : "[114,%d][800,%d]",
                    text == null ? node("chat_ui_row_image", "ImageView", "", "[114,%d][800,%d]", "")
                            : node("chat_ui_message_text", "TextView", text, "[114,%d][800,%d]", ""));
            String head = own ? "" : node("chat_ui_row_thumbnail", "ImageView", "", "[20,%d][100,T+80]", "")
                    + node("chat_ui_row_sender", "TextView", "sender 1", "[116,%d][300,T+40]", "");
            String time = (minute / 60 >= 12 ? "下午 " : "上午 ") + ((minute / 60 + 11) % 12 + 1) + ":" + String.format("%02d", minute % 60);
            String stamp = node("chat_ui_row_timestamp", "TextView", time, "[850,B-40][950,%d]", "");
            if (text == null && random.nextInt(3) > 0) {
                expired.add(rows.size());
            }
            add(text != null ? height : 278 + FALLS, node("", "FrameLayout", "", "[0,%d][1080,%d]",
                    node("chat_ui_row_swipeable_framelayout", "FrameLayout", "", "[0,%d][1080,%d]", head + body + stamp)));
        }

        /** Expired photos coming into view are laid out high, and fall together: what is under them moves up. */
        private void layOut(double asked) {
            for (int row : falling) {
                heights.set(row, heights.get(row) - FALLS);
                total -= FALLS;
                fallen.add(row);
            }
            falling.clear();
            double at = 0;
            for (int i = 0; i < rows.size(); i++) {
                double low = at + heights.get(i);
                // One that was out of view is laid out anew each time.
                if (fallen.contains(i) && (low <= position || at >= position + HEIGHT)) {
                    fallen.remove(i);
                    heights.set(i, heights.get(i) + FALLS);
                    total += FALLS;
                    position += low <= position ? FALLS : 0.0;
                    low += FALLS;
                }
                at = low;
            }
            double before = position;
            position = Math.max(0, Math.min(Math.max(0, total - HEIGHT), position - Math.round(asked)));
            went = before - position;
            at = 0;
            for (int i = 0; i < rows.size(); i++) {
                double low = at + heights.get(i);
                if (expired.contains(i) && !fallen.contains(i) && low > position && at < position + HEIGHT) {
                    if (random.nextInt(4) == 0) {
                        falling.add(i);
                    } else {
                        fallen.add(i);
                        heights.set(i, heights.get(i) - FALLS);
                        total -= FALLS;
                        low -= FALLS;
                    }
                }
                at = low;
            }
            position = Math.max(0, Math.min(Math.max(0, total - HEIGHT), position));
        }

        private void add(double height, String row) {
            rows.add(row);
            heights.add(height);
            total += height;
        }

        @Override
        public Node look() {
            looks += 1;
            if (breaksAt > 0 && looks == breaksAt) {
                throw new IllegalStateException("made up");
            }
            boolean late = tornFor > 0;
            tornFor -= late ? 1 : 0;
            StringBuilder list = new StringBuilder();
            double at = -position;
            for (int i = 0; i < rows.size(); i++) {
                double top = TOP + at + (late && i < tornFrom ? tornBy : 0.0);
                double bottom = top + heights.get(i);
                at += heights.get(i);
                if (bottom <= TOP || top >= TOP + HEIGHT) {
                    continue;
                }
                // Android tells only the part of a row that is in view, and of what is in it
                // only what is in view too: the sender stands at the top, the time at the bottom.
                long t = Math.round(Math.max(top, TOP));
                long b = Math.round(Math.min(bottom, TOP + HEIGHT));
                String row = rows.get(i);
                if (top < TOP - 80) {
                    row = row.replaceAll("<node text=\"[^\"]*\" resource-id=\"[^\"]*chat_ui_row_(thumbnail|sender)\"[^>]*></node>", "");
                }
                if (bottom > TOP + HEIGHT + 40) {
                    row = row.replaceAll("<node text=\"[^\"]*\" resource-id=\"[^\"]*chat_ui_row_timestamp\"[^>]*></node>", "");
                }
                row = row.replace("T+80", String.valueOf(Math.min(b, t + 80))).replace("T+40", String.valueOf(Math.min(b, t + 40)))
                        .replace("B-40", String.valueOf(Math.max(t, b - 40)));
                list.append(row.replaceAll("\\[(\\d+),%d\\]\\[(\\d+),%d\\]", "[$1," + t + "][$2," + b + "]").replace("%d", String.valueOf(b)));
            }
            String title = node(Phone.CHAT_TITLE, "TextView", "Made up", "[180,160][650,230]", "");
            String all = node(Phone.MESSAGE_LIST, "RecyclerView", "", "[0," + (long) TOP + "][1080," + (long) (TOP + HEIGHT) + "]", list.toString());
            return XmlDump.parse("<hierarchy>" + node("", "FrameLayout", "", "[0,0][1080,2400]", title + all) + "</hierarchy>");
        }

        @Override
        public void drag(double x, double from, double to) {
            // A list goes a little less far than the finger, and not past its ends.
            double asked = (to - from) * (0.9 + random.nextDouble() * 0.08);
            if (!expired.isEmpty()) {
                layOut(asked);
                return;
            }
            double before = position;
            position = Math.max(0, Math.min(Math.max(0, total - HEIGHT), position - Math.round(asked)));
            went = before - position;
            if (torn > 0 && random.nextInt(100) < torn && went != 0.0) {
                tornFor = 1 + random.nextInt(3);
                tornBy = random.nextBoolean() ? 31 : 35;
                double under = 0;
                double cut = position + random.nextInt((int) HEIGHT);
                for (tornFrom = 0; tornFrom < rows.size() && under < cut; tornFrom++) {
                    under += heights.get(tornFrom);
                }
            }
            if (!lively || went == 0.0) {
                return;
            }
            if (random.nextInt(25) == 0) {
                went += 136;
            }
            if (random.nextInt(4) == 0) {
                // And a few points, now and then.
                went += random.nextInt(13) - 6;
            }
            if (random.nextInt(7) == 0) {
                // One of the rows in view changes its height, and those over it or those under
                // it make room.
                double at = 0;
                List<Integer> inView = new ArrayList<Integer>();
                for (int i = 0; i < rows.size(); i++) {
                    if (at + heights.get(i) > position && at < position + HEIGHT && heights.get(i) < 1000.0) {
                        inView.add(i);
                    }
                    at += heights.get(i);
                }
                if (!inView.isEmpty()) {
                    int row = inView.get(random.nextInt(inView.size()));
                    double by = new double[] {-35, -31, 35, 77, 134}[random.nextInt(5)];
                    heights.set(row, heights.get(row) + by);
                    total += by;
                    if (random.nextBoolean()) {
                        position = Math.max(0, position + by);
                    }
                }
            }
        }

        @Override
        public Double scrolled() {
            return tells ? Double.valueOf(went) : null;
        }

        @Override
        public boolean stopping() {
            return false;
        }

        @Override
        public void pause(long milliseconds) {}

        @Override
        public void progress(int rows, LocalDate oldest) {}

        /** After which look the screen breaks (0: never). */
        int breaksAt;

        @Override
        public String large(Node place, double y) {
            return "large " + place.label;
        }

        @Override
        public List<String> pictures(List<Node> places, List<String> kinds) {
            List<String> taken = new ArrayList<String>();
            for (Node place : places) {
                taken.add("picture of " + place.label);
            }
            return taken;
        }
    }

    /** Days in words nobody knows: refused where there is no other, else read as far as they are known. */
    private static void strange() throws Exception {
        LocalDate today = LocalDate.of(2026, 12, 27);
        try {
            FakeChat.strangeUntil = 1000;
            String said = "";
            try {
                new Reader(new FakeChat(7, 60, true, false), today, 0).read();
            } catch (Reader.NotUnderstood none) {
                said = none.words;
            }
            check("strange days are refused", said, "xyz 51");
            FakeChat.strangeUntil = 30;
            FakeChat chat = new FakeChat(7, 100, true, false);
            Transcript read = new Reader(chat, today, 0).read();
            check("strange days end the reading", read.reachedStart, false);
            check("and are told", read.gaps, 1);
            // The days are 0, 17, 34, ...: from the third on they are known.
            LocalDate known = LocalDate.of(2026, 3, 4);
            check("nothing under a wrong day", read.lines.get(0).date, known);
            int wanted = 0;
            for (Transcript.Line line : chat.truth) {
                wanted += line.date.isBefore(known) ? 0 : 1;
            }
            check("all that is newer is there", read.lines.size(), wanted);
        } finally {
            FakeChat.strangeUntil = 0;
        }
    }

    /** Chats read without the device's word that came out a line or two off. */
    private static int inexact;

    private static String key(Transcript.Line line) {
        return line.date + " " + line.time + " " + line.sender + " " + line.text;
    }

    /** Lively chats: what is lost and what is written twice, over all of them. */
    private static void lively(int torn) throws Exception {
        int lines = 0;
        int lost = 0;
        int twice = 0;
        int nameless = 0;
        int gaps = 0;
        int begun = 0;
        int disordered = 0;
        int chats = Integer.getInteger("lively", 150);
        for (int seed = 1; seed <= chats; seed++) {
            FakeChat chat = new FakeChat(1000 + seed, 250, true, true);
            chat.torn = torn;
            Transcript read = new Reader(chat, LocalDate.of(2026, 12, 27), 0).read();
            List<String> wanted = new ArrayList<String>();
            for (Transcript.Line line : chat.truth) {
                wanted.add(key(line));
            }
            lines += wanted.size();
            List<String> left = new ArrayList<String>(wanted);
            List<String> got = new ArrayList<String>();
            for (Transcript.Line line : read.lines) {
                got.add(key(line));
                if (line.sender == null && line.time != null) {
                    // Kept, and told to be of a sender that was not seen.
                    String end = " " + line.text;
                    for (String one : left) {
                        if (one.startsWith(line.date + " " + line.time + " ") && one.endsWith(end)) {
                            got.set(got.size() - 1, one);
                            left.remove(one);
                            nameless += 1;
                            break;
                        }
                    }
                } else if (!left.remove(key(line))) {
                    twice += 1;
                    if (Boolean.getBoolean("show")) {
                        System.out.println("  lively " + seed + " too many <" + key(line) + ">, a reading of "
                                + java.util.Collections.frequency(wanted, key(line)));
                    }
                }
            }
            lost += left.size();
            if (Boolean.getBoolean("show")) {
                for (String one : left) {
                    System.out.println("  lively " + seed + " lost <" + one + "> which the chat has "
                            + java.util.Collections.frequency(wanted, one) + " times");
                }
            }
            if (Boolean.getBoolean("show") && left.isEmpty() && got.size() == wanted.size() && !got.equals(wanted)) {
                int at = 0;
                while (got.get(at).equals(wanted.get(at))) {
                    at += 1;
                }
                System.out.println("  lively " + seed + " in another order from " + at + ": " + got.subList(at, Math.min(at + 5, got.size()))
                        + " for " + wanted.subList(at, Math.min(at + 5, got.size())));
            }
            disordered += left.isEmpty() && got.size() == wanted.size() && !got.equals(wanted) ? 1 : 0;
            gaps += read.gaps;
            begun += read.reachedStart ? 1 : 0;
        }
        System.out.println("lively chats, " + torn + " of 100 looks torn: " + chats + ", lines " + lines + ", lost " + lost + ", too many " + twice + ", sender not known " + nameless
                + ", whole but out of order " + disordered + ", gaps " + gaps + ", read to the beginning " + begun);
        check("lively chats: nothing lost", lost, 0);
        // Short rows that read alike and make room for more than their own height can be written
        // twice: a known limit, held small. A line too many is better than one that is lost.
        check("lively chats: few lines twice", twice * 1000 <= lines, true);
        check("lively chats: few without their sender", nameless * 1000 <= lines, true);
        check("lively chats: in order", disordered, 0);
        check("lively chats: read to the beginning", begun, chats);
    }

    /** Chats of two texts said by turns, with expired photos, on screens of several heights. */
    private static void alike(boolean longOnes) throws Exception {
        double height = FakeChat.HEIGHT;
        int lines = 0;
        int lost = 0;
        int twice = 0;
        int gaps = 0;
        int begun = 0;
        int same = 0;
        int looks = 0;
        int chats = Integer.getInteger("alike", 40);
        try {
            for (double high : new double[] {1200.0, 1500.0, 1930.0, 2400.0}) {
                FakeChat.HEIGHT = high;
                for (int seed = 1; seed <= chats; seed++) {
                    FakeChat chat = new FakeChat(5000 + seed, 90, longOnes);
                    Transcript read = new Reader(chat, LocalDate.of(2026, 12, 27), 0).read();
                    List<String> left = new ArrayList<String>();
                    List<String> got = new ArrayList<String>();
                    for (Transcript.Line line : chat.truth) {
                        left.add(key(line));
                    }
                    int most = left.size();
                    for (Transcript.Line line : read.lines) {
                        got.add(key(line));
                    }
                    boolean whole = got.equals(left);
                    int extra = 0;
                    for (int at = 0; at < got.size(); at++) {
                        if (!left.remove(got.get(at))) {
                            extra += 1;
                            if (Boolean.getBoolean("show") && read.gaps == 0) {
                                System.out.println("  alike, too many: " + got.subList(Math.max(0, at - 3), Math.min(got.size(), at + 3)) + " at " + at);
                            }
                        }
                    }
                    if (!whole && Boolean.getBoolean("show")) {
                        System.out.println("  alike " + (int) high + " " + seed + ": " + got.size() + " of " + most + " in " + chat.looks + ", lost "
                                + left.size() + ", too many " + extra + ", gaps " + read.gaps + ", begun " + read.reachedStart);
                    }
                    lines += most;
                    lost += left.size();
                    twice += extra;
                    gaps += read.gaps;
                    begun += read.reachedStart ? 1 : 0;
                    same += whole ? 1 : 0;
                    looks += chat.looks;
                }
            }
        } finally {
            FakeChat.HEIGHT = height;
        }
        System.out.println("chats of the same two texts, " + (longOnes ? "long ones and " : "") + "expired photos between: " + 4 * chats + ", lines " + lines + ", lost " + lost
                + ", too many " + twice + ", gaps " + gaps + ", line for line " + same + ", read to the beginning " + begun + ", looks " + looks);
        check("the same two texts: nothing lost", lost, 0);
        check("the same two texts: nothing twice", twice, 0);
        check("the same two texts: line for line", same, 4 * chats);
        check("the same two texts: read to the beginning", begun, 4 * chats);
    }

    private static void chats() throws Exception {
        int chats = Integer.getInteger("chats", 40);
        for (int seed = 1; seed <= chats; seed++) {
            for (int tells = 0; tells < 2; tells++) {
                FakeChat chat = new FakeChat(seed, 60 + seed * 7, tells == 1, false);
                Transcript read = new Reader(chat, LocalDate.of(2026, 12, 27), 0).read();
                String what = "made-up chat " + seed + (tells == 1 ? " (device tells)" : " (rows tell)");
                StringBuilder got = new StringBuilder();
                for (Transcript.Line line : read.lines) {
                    got.append(line.date).append(' ').append(line.time).append(' ').append(line.sender).append(' ').append(line.text).append('\n');
                }
                StringBuilder wanted = new StringBuilder();
                for (Transcript.Line line : chat.truth) {
                    wanted.append(line.date).append(' ').append(line.time).append(' ').append(line.sender).append(' ').append(line.text).append('\n');
                }
                boolean same = got.toString().equals(wanted.toString());
                if (!same) {
                    String[] g = got.toString().split("\n");
                    String[] w = wanted.toString().split("\n");
                    int at = 0;
                    while (at < g.length && at < w.length && g[at].equals(w[at])) {
                        at += 1;
                    }
                    System.out.println("  " + what + ": lines " + g.length + " of " + w.length + ", first difference at " + at
                            + ": got <" + (at < g.length ? g[at] : "") + "> wanted <" + (at < w.length ? w[at] : "") + ">");
                }
                if (tells == 1) {
                    check(what + " lines", same, true);
                } else {
                    // Without the device's word, photos that stand alike one after another
                    // can be laid one too close: a known limit, counted here and held small.
                    inexact += same ? 0 : 1;
                    check(what + " lines but two", Math.abs(read.lines.size() - chat.truth.size()) <= 2, true);
                }
                check(what + " reached start", read.reachedStart, true);
                check(what + " gaps", read.gaps, 0);
            }
        }
    }

    private static Node part(String cls, String text, double x, double y, double right, double bottom) {
        Node node = new Node();
        node.cls = cls;
        node.text = text;
        node.x = x;
        node.y = y;
        node.width = right - x;
        node.height = bottom - y;
        return node;
    }

    private static Node chatRow(boolean named, String title, double y, boolean unread) {
        Node row = part("View", "", 0, y, 1008, y + 153);
        row.children.add(part("View", "", 37, y + 24, 145, y + 132));
        row.children.add(part("TextView", title, 176, y + 23, 480, y + 78));
        row.children.add(part("TextView", "(1,234)", 480, y + 28, 606, y + 73));
        row.children.add(part("TextView", "see you (5)", 176, y + 83, 865, y + 131));
        row.children.add(part("TextView", "2026/12/20", 790, y + 39, 972, y + 72));
        if (unread) {
            row.children.add(part("TextView", "3", 930, y + 80, 972, y + 120));
        }
        String[] names = {"", "name", "member_count", "last_message", "date", "unread_message_count"};
        for (int at = 0; named && at < row.children.size(); at++) {
            row.children.get(at).id = names[at];
        }
        return row;
    }

    /** The list of chats, of both kinds LINE has. */
    private static void chatList() {
        LocalDate today = LocalDate.of(2026, 12, 27);
        for (int named = 0; named < 2; named++) {
            Node screen = part("FrameLayout", "", 0, 0, 1008, 2244);
            Node list = part("View", "", 0, 619, 1008, 2079);
            list.id = named == 1 ? "chat_list_recycler_view" : "";
            list.children.add(chatRow(named == 1, "Book club", 619, false));
            list.children.add(chatRow(named == 1, "Choir", 772, true));
            list.children.add(chatRow(named == 1, "Under the tabs", 1950, false));
            Node tabs = part("View", "", 0, 1999, 1008, 2190);
            tabs.id = "main_tab_container";
            Node tab = part("View", "", 230, 1999, 374, 2190);
            tab.id = "bnb_chat";
            tab.selected = true;
            tabs.children.add(tab);
            screen.children.add(list);
            screen.children.add(tabs);
            ChatList read = ChatList.of(screen, today);
            check("chats in the list", read.rows.size(), 3);
            ChatList.Row first = read.rows.get(0);
            check("a chat", first.title + first.members + first.last + first.day + first.unread, "Book club(1,234)see you (5)2026-12-20false");
            check("an unread chat", read.rows.get(1).unread, true);
            check("in reach", read.inReach(first) + " " + read.inReach(read.rows.get(2)), "true false");
            Node quiet = part("View", "", 0, 925, 1008, 1078);
            quiet.children.add(part("View", "", 37, 949, 145, 1057));
            quiet.children.add(part("TextView", "Quiet", 176, 974, 480, 1029));
            quiet.children.get(1).id = named == 1 ? "name" : "";
            // The dot as LINE names it, which holds the number; then without its name.
            Node dotted = chatRow(named == 1, "Band", 1078, false);
            Node dot = part("View", "", 928, 1150, 972, 1194);
            dot.id = "square_unread_count";
            dot.children.add(part("TextView", "2", 940, 1155, 960, 1190));
            dotted.children.add(dot);
            // Cut off over its dot.
            Node cut = part("View", "", 0, 1231, 1008, 1311);
            cut.children.addAll(chatRow(named == 1, "Cut", 1231, false).children);
            list.children.addAll(Arrays.asList(quiet, dotted, cut));
            read = ChatList.of(screen, today);
            check("all the chats", read.rows.size(), 6);
            ChatList.Row silent = read.rows.get(3);
            check("nothing told", silent.title + silent.unsure + silent.unread, "Quiettruefalse");
            check("something told", first.unsure + " " + read.rows.get(4).unsure, "false false");
            check("the dot has a name", read.rows.get(4).unread, true);
            check("a row cut off", read.inReach(read.rows.get(5)) + " " + read.inReach(silent), "false true");
            if (named == 0) {
                dot.id = "";
                check("the dot has none", ChatList.of(screen, today).rows.get(4).unread, true);
            }
            tab.selected = false;
            check("another tab", ChatList.of(screen, today) == null, named == 0);
        }
    }

    private static ChatList.Row row(String title, String last, int day) {
        ChatList.Row row = new ChatList.Row();
        row.title = title;
        row.last = last;
        row.day = LocalDate.of(2026, 12, day);
        return row;
    }

    private static void known() {
        Known known = new Known("");
        ChatList.Row club = row("Book club", "a \"b\"", 20);
        check("nothing known", known.unchanged(club) + " " + known.since(club), "false null");
        known.read(club, LocalDate.of(2026, 12, 20));
        known.read(row("Choir", "x", 3), LocalDate.of(2026, 12, 3));
        known = new Known(known.json());
        check("known", known.unchanged(club) + " " + known.since(club), "true 2026-12-20");
        ChatList.Row later = row("Book club", "new", 21);
        check("written in", known.unchanged(later) + " " + known.since(later), "false 2026-12-20");
        // A second chat of the same title: from then on both are read as a whole, and each is
        // known by what its row says.
        known.read(later, LocalDate.of(2026, 12, 21));
        ChatList.Row other = row("Book club", "other", 1);
        check("another of that title", known.unchanged(other) + " " + known.since(other), "false null");
        known.read(other, LocalDate.of(2026, 12, 1));
        known = new Known(known.json());
        check("both known", known.unchanged(later) + " " + known.unchanged(other) + " " + known.since(row("Book club", "n", 22)), "true true null");
        known.forget(other);
        check("forgotten", known.unchanged(other), false);
        check("no words kept", known.json().contains("Book club") || known.json().contains("new"), false);
        check("not understood", new Known("[1").unchanged(club), false);
    }

    /** A chat written in while a run goes on is the same chat; two of one title are two. */
    private static void done() {
        ChatList list = new ChatList();
        Done done = new Done();
        ChatList.Row club = row("Book club", "a", 20);
        list.rows.add(club);
        check("a chat", done.isNew(list, club) + " " + done.isNew(list, club), "true false");
        list.rows.set(0, row("Book club", "b", 21));
        check("written in meanwhile", done.isNew(list, list.rows.get(0)), false);
        list.rows.set(0, row("Book club", "c", 3));
        check("an older one of that title", done.isNew(list, list.rows.get(0)), true);
        Done both = new Done();
        list.rows.set(0, club);
        list.rows.add(row("Book club", "d", 20));
        ChatList end = new ChatList();
        end.rows.add(row("Book club", "e", 21));
        end.rows.add(row("Book club", "d", 20));
        for (ChatList.Row one : end.rows) {
            one.y = 18;
            one.height = 150;
        }
        check("the end of the list gives way a little", end.standsAs(list), true);
        end.rows.get(0).y = 90;
        check("a list that moved", end.standsAs(list), false);
        end.rows.set(1, row("Book club", "f", 19));
        end.rows.get(0).y = 0;
        check("other chats of one title", end.standsAs(list), false);
        check("two at a time", both.isNew(list, club) + " " + both.isNew(list, list.rows.get(1)) + " " + both.count(), "true true 2");
    }

    /** What LINE lays over its list is told from what only holds it. */
    private static void covered() {
        Node screen = part("FrameLayout", "", 0, 0, 1080, 2400);
        Node list = part("RecyclerView", "", 0, 276, 1080, 2206);
        Node photo = part("ImageView", "", 120, 500, 620, 900);
        list.children.add(photo);
        Node layer = part("FrameLayout", "", 0, 276, 1080, 2206);
        layer.children.add(part("ImageView", "", 0, 276, 1080, 528));
        layer.children.add(part("ImageView", "", 960, 2088, 1068, 2200));
        screen.children.addAll(Arrays.asList(part("TextView", "", 0, 132, 1080, 276), list, layer,
                part("EditText", "", 0, 2206, 1080, 2400)));
        List<Node> over = Phone.over(screen, list);
        check("what lies over the list", over.size(), 2);
        check("a little of the photo", Phone.hidden(photo, over), 0.07);
        check("nothing of a lower one", Phone.hidden(part("ImageView", "", 120, 900, 620, 1200), over), 0.0);
        check("touched in its middle", Phone.touchable(part("ImageView", "", 120, 900, 620, 1200), 276, 1930), 1050.0);
        check("under the advertisement", Phone.touchable(part("ImageView", "", 120, 276, 620, 1000), 276, 1930) > 796.0, true);
        check("too near the top", Double.isNaN(Phone.touchable(part("ImageView", "", 120, 300, 620, 800), 276, 1930)), true);
        check("all of a higher one", Phone.hidden(part("ImageView", "", 120, 300, 620, 500), over), 1.0);
    }

    /** LINE's screen with a photo on it, by the places its parts were seen at. */
    private static void viewer() {
        Node screen = part("FrameLayout", "", 0, 0, 1080, 2400);
        Node photo = part("ImageView", "", 3, 128, 1077, 2400);
        photo.id = "zoom_image_view";
        Node header = part("ViewGroup", "", 0, 128, 1080, 254);
        Node shade = part("View", "", 0, 1838, 1080, 2203);
        shade.id = "chat_gallery_reaction_dim_background_view";
        Node bar = part("ViewGroup", "", 0, 2203, 1080, 2400);
        screen.children.addAll(Arrays.asList(photo, header, shade, part("ImageView", "", 964, 2095, 1056, 2187), bar));
        Viewer room = Viewer.of(screen, 0.0);
        check("the room for a photo", room.y + " " + (room.y + room.height) + " " + room.waits, "254.0 2095.0 false");
        check("3 by 4 fits, 9 by 16 does not", room.high > 4.0 / 3.0 && room.high < 16.0 / 9.0, true);
        check("under this app's bar", Viewer.of(screen, 400.0).y, 400.0);
        check("no photo", Viewer.of(header, 0.0), null);
        int[] dots = new int[6 * 5];
        dots[6 * 1 + 2] = 0xff808080;
        dots[6 * 3 + 4] = 0xff000010;
        check("what is not black", Arrays.toString(Viewer.onBlack(dots, 6)), "[2, 1, 3, 3]");
        check("all black", Viewer.onBlack(new int[30], 6), null);
    }

    /** A picture taken of a message stays with it, however the list is laid anew. */
    private static void pictures() {
        Strip strip = new Strip();
        List<Strip.Seen> first = look(100, "one", "two", "three");
        first.get(1).item.pictureKind = "image";
        strip.add(first, 0);
        first.get(1).item.picture = "a.jpg";
        List<Strip.Seen> again = look(400, "zero", "one", "two", "three");
        again.get(2).item.pictureKind = "image";
        strip.add(again, 350);
        int found = 0;
        for (Item item : strip.oldestFirst()) {
            found += "a.jpg".equals(item.picture) ? 1 : 0;
        }
        check("the picture stays", found, 1);
        Transcript transcript = new Transcript();
        Transcript.Line line = new Transcript.Line();
        line.date = LocalDate.of(2026, 12, 20);
        line.time = "10:00";
        line.sender = "";
        line.text = "[照片]";
        line.kind = "image";
        line.picture = "a.jpg";
        transcript.lines.add(line);
        check("the picture is told", transcript.json().contains("\"media\": {\"file\": \"a.jpg\", \"kind\": \"image\", \"preview\": true}"), true);
    }

    /** The end of a row 153 high, as on a phone: 130 across and 92 down. */
    private static boolean marked(int x, int y, int width, int height, int colour) {
        int[] dots = new int[130 * 92];
        java.util.Arrays.fill(dots, 0xff202020);
        for (int at = 0; at < dots.length; at++) {
            if (at % 130 >= x && at % 130 < x + width && at / 130 >= y && at / 130 < y + height) {
                dots[at] = colour;
            }
        }
        return Mark.in(dots, 130, 153);
    }

    private static void mark() {
        check("a mark", marked(50, 20, 33, 54, 0xff44ac54), true);
        check("no mark", marked(0, 0, 0, 0, 0), false);
        check("a grey pin", marked(50, 20, 33, 54, 0xff8c918c), false);
        check("a little of a colour", marked(50, 20, 8, 8, 0xff44ac54), false);
        check("a button over the row", marked(50, 0, 80, 92, 0xff44ac54), false);
        check("dots of nothing", Mark.in(new int[0], 0, 153), false);
    }

    public static void main(String[] arguments) throws Exception {
        chatList();
        known();
        mark();
        pictures();
        viewer();
        covered();
        done();
        strips();
        sliver();
        cutOff();
        card();
        keptLooks();
        lines();
        sides();
        smallPictures();
        phone();
        chats();
        strange();
        alike(false);
        alike(true);
        lively(0);
        lively(6);
        System.out.println("made-up chats not read line for line where the device does not tell: " + inexact);
        System.out.println(passed + " passed, " + failed + " failed");
        if (failed > 0) {
            System.exit(1);
        }
    }
}
