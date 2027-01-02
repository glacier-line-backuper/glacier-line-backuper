package app.glacier.linebackuper;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.time.LocalDate;
import java.time.LocalTime;
import java.util.ArrayList;
import java.util.List;

/**
 * Joins the looks a reading kept (`rows.txt`, `trace=2`) once more, without the phone:
 * java -cp build/test app.glacier.linebackuper.Looks rows.txt today title out.json
 */
final class Looks {
    private Looks() {
    }

    private static String word(String kept) {
        if (kept.equals("\\0")) {
            return null;
        }
        StringBuilder out = new StringBuilder();
        for (int at = 0; at < kept.length(); at++) {
            char one = kept.charAt(at);
            if (one == '\\' && at + 1 < kept.length()) {
                at += 1;
                char next = kept.charAt(at);
                out.append(next == 'n' ? '\n' : next == 'r' ? '\r' : next == 't' ? '\t' : next);
            } else {
                out.append(one);
            }
        }
        return out.toString();
    }

    static Strip.Seen row(String line) {
        String[] all = line.split("\t", -1);
        Strip.Seen row = new Strip.Seen();
        row.top = Double.parseDouble(all[1]);
        row.height = Double.parseDouble(all[2]);
        row.upper = Boolean.parseBoolean(all[3]);
        LocalTime time = word(all[12]) == null ? null : LocalTime.parse(all[12]);
        if (all[0].equals("item")) {
            Item item = new Item();
            item.kind = Integer.parseInt(all[4]);
            item.date = word(all[5]) == null ? null : LocalDate.parse(all[5]);
            item.month = Integer.parseInt(all[6]);
            item.day = Integer.parseInt(all[7]);
            item.sender = Integer.parseInt(all[8]);
            item.name = word(all[9]);
            item.text = word(all[10]);
            item.time = time;
            row.item = item;
            row.text = item.key();
        } else {
            Piece piece = new Piece();
            piece.sender = Integer.parseInt(all[8]);
            piece.name = word(all[9]);
            piece.text = word(all[10]);
            piece.said = word(all[11]);
            piece.time = time;
            row.piece = piece;
            row.text = "part of " + (piece.said != null ? piece.said : piece.text);
        }
        return row;
    }

    public static void main(String[] arguments) throws Exception {
        Strip strip = new Strip();
        List<Strip.Seen> now = null;
        double expected = 0.0;
        boolean sure = false;
        boolean rests = false;
        List<String> lines = new ArrayList<String>(Files.readAllLines(Paths.get(arguments[0]), StandardCharsets.UTF_8));
        lines.add("look\t0\tfalse\tfalse");
        for (String line : lines) {
            if (!line.startsWith("look\t")) {
                if (!line.isEmpty()) {
                    now.add(row(line));
                }
                continue;
            }
            if (now != null) {
                strip.sure = sure;
                strip.rests = rests;
                strip.add(now, expected);
            }
            String[] all = line.split("\t");
            now = new ArrayList<Strip.Seen>();
            expected = Double.parseDouble(all[1]);
            sure = Boolean.parseBoolean(all[2]);
            rests = Boolean.parseBoolean(all[3]);
        }
        Transcript transcript = new Transcript();
        transcript.title = arguments[2];
        transcript.gaps = strip.gaps;
        List<Item> items = strip.oldestFirst();
        // Where parts could not be kept: by how many lines are newer.
        StringBuilder newer = new StringBuilder();
        for (int place : strip.loosePlaces) {
            int count = 0;
            for (Item item : items.subList(place, items.size())) {
                count += item.kind == Item.DATE || item.kind == Item.DAY_WITHOUT_YEAR ? 0 : 1;
            }
            newer.append(' ').append(count);
        }
        transcript.lines.addAll(Transcript.toLines(items, LocalDate.parse(arguments[1]), arguments[2]));
        transcript.gaps += strip.loose;
        Files.write(Paths.get(arguments[3]), transcript.json().getBytes(StandardCharsets.UTF_8));
        System.out.println(lines.size() + " lines kept, " + transcript.lines.size() + " lines of the chat, gaps " + transcript.gaps + ", looks joined to nothing " + strip.gaps + ", rows in the room of others " + strip.crowded + ", parts not kept, with so many newer:" + newer);
    }
}
