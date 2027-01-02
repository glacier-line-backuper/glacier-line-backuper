package app.glacier.linebackuper;

import java.time.LocalDate;
import java.util.ArrayList;
import java.util.List;

/** One chat, read, in the form the server takes it over. */
final class Transcript {
    static final String FORMAT = "glb-line-transcript/2";
    static final String SOURCE = "line-android-app";

    /** One line of a chat. */
    /**
     * What LINE writes over the first message that was not read yet, in each of its languages. It is
     * no part of the chat: it is gone once the chat was seen.
     */
    private static final java.util.Set<String> UNREAD_BELOW = new java.util.HashSet<>(java.util.Arrays.asList(
            "以下為尚未閱讀的訊息", "未读消息", "ここから未読メッセージ", "Unread messages below",
            "ข้อความที่ยังไม่อ่าน", "읽지않은 메시지", "Pesan yang belum dibaca", "Mensajes sin leer",
            "Okunmayan Mesaj", "Непрочитанные сообщение внизу"));

    static final class Line {
        LocalDate date;
        /** `HH:MM`, as LINE shows it; null for a line LINE shows no time with: a notice. */
        String time;
        /** Null for a notice, empty for a message of the signed-in user. */
        String sender;
        String text;
        /** What the message is a picture of, where it is one, and the picture's file. */
        String kind;
        String picture;
    }

    /** What ended a reading. Everything but the first leaves older messages unread. */
    enum Ended {
        BEGINNING("beginning"),
        SINCE("since"),
        TIME("time"),
        STOPPED("stopped"),
        LINES("lines"),
        LEFT("left"),
        STUCK("stuck"),
        WORDS("words"),
        FAILED("failed");

        final String name;

        Ended(String name) {
            this.name = name;
        }
    }

    /** Until a reading says how it ended, it broke off. */
    Ended ended = Ended.FAILED;
    String title = "";
    /** False if reading stopped before the beginning of what the app holds. */
    boolean reachedStart;
    /** Whether reading began where the chat stood: what is newer than the last line is not here. */
    boolean fromHere;
    /** How often the list jumped while it was read, so that messages may be missing there. */
    int gaps;
    final List<Line> lines = new ArrayList<Line>();

    /** The first day that is here as a whole, where the chat is not whole; null where it is. */
    LocalDate readBackTo() {
        return ended == Ended.BEGINNING || lines.isEmpty() ? null : lines.get(0).date;
    }

    /** How many messages stand before the first day divider: they have no date. */
    static int undated(List<Item> items) {
        int count = 0;
        for (Item item : items) {
            if (item.kind == Item.DATE || item.kind == Item.DAY_WITHOUT_YEAR) {
                break;
            }
            if (item.kind == Item.MESSAGE) {
                count += 1;
            }
        }
        return count;
    }

    /**
     * Turn the gathered rows into lines. Rows before the first day divider have no date and are
     * left out. `title` names the sender where a chat between two people does not.
     */
    static List<Line> toLines(List<Item> items, LocalDate today, String title) {
        // A divider without a year is the latest such day that is not after the divider below it.
        LocalDate limit = today;
        for (int at = items.size() - 1; at >= 0; at--) {
            Item item = items.get(at);
            if (item.kind == Item.DATE) {
                limit = item.date;
            } else if (item.kind == Item.DAY_WITHOUT_YEAR) {
                LocalDate date = Parse.latestNotAfter(item.month, item.day, limit);
                if (date != null) {
                    limit = date;
                    items.set(at, Item.date(date));
                }
            }
        }
        List<Line> lines = new ArrayList<Line>();
        LocalDate day = null;
        // Who wrote the message before, if it was not the user.
        String before = null;
        // A chat is named after the other person only where there is one other person: where
        // somebody of another name wrote, it says nothing of who sent a message.
        boolean several = false;
        for (Item item : items) {
            several |= item.kind == Item.MESSAGE && item.sender == Item.NAMED && !item.name.equals(title);
        }
        for (Item item : items) {
            if (item.kind == Item.DATE) {
                day = item.date;
            } else if (item.kind == Item.MESSAGE) {
                String sender = item.sender == Item.ME ? ""
                        : item.sender == Item.NAMED ? item.name
                        : item.sender == Item.UNKNOWN ? null
                        : before != null ? before
                        : several ? null : title;
                before = sender == null || sender.isEmpty() ? null : sender;
                if (day == null) {
                    continue;
                }
                Line line = new Line();
                line.date = day;
                line.time = String.format(java.util.Locale.ROOT, "%02d:%02d", item.time.getHour(), item.time.getMinute());
                line.sender = sender;
                line.text = item.text;
                line.kind = item.pictureKind;
                line.picture = item.picture;
                lines.add(line);
            } else if (item.kind == Item.NOTICE) {
                if (day == null || item.text.isEmpty() || UNREAD_BELOW.contains(item.text.trim())) {
                    continue;
                }
                Line line = new Line();
                line.date = day;
                line.text = item.text;
                lines.add(line);
            }
        }
        return lines;
    }

    String json() {
        StringBuilder out = new StringBuilder();
        out.append("{\n  \"format\": ");
        Json.quoted(FORMAT, out);
        out.append(",\n  \"source\": ");
        Json.quoted(SOURCE, out);
        out.append(",\n  \"title\": ");
        Json.quoted(title, out);
        out.append(",\n  \"reached_start\": ").append(reachedStart);
        out.append(",\n  \"ended\": ");
        Json.quoted(ended.name, out);
        if (readBackTo() != null) {
            out.append(",\n  \"read_back_to\": ");
            Json.quoted(lines.get(0).date.toString(), out);
        }
        if (fromHere && !lines.isEmpty()) {
            // This day itself may be here in part only.
            out.append(",\n  \"read_from\": ");
            Json.quoted(lines.get(lines.size() - 1).date.toString(), out);
        }
        out.append(",\n  \"gaps\": ").append(gaps);
        out.append(",\n  \"lines\": [");
        for (int at = 0; at < lines.size(); at++) {
            Line line = lines.get(at);
            out.append(at == 0 ? "\n" : ",\n");
            out.append("    {\n      \"date\": ");
            Json.quoted(line.date.toString(), out);
            if (line.time != null) {
                out.append(",\n      \"time\": ");
                Json.quoted(line.time, out);
            }
            if (line.sender != null) {
                out.append(",\n      \"sender\": ");
                Json.quoted(line.sender, out);
            } else if (line.time != null) {
                // A message LINE does not tell the sender of; a notice has none.
                out.append(",\n      \"sender\": null");
            }
            out.append(",\n      \"text\": ");
            Json.quoted(line.text, out);
            if (line.picture != null) {
                out.append(",\n      \"kind\": ").append(Json.quoted(line.kind.equals("image") ? "photo" : line.kind));
                // (A sticker is as large on screen as it is; a photo is not.)
                out.append(",\n      \"media\": {\"file\": ").append(Json.quoted(line.picture)).append(", \"kind\": ")
                        .append(Json.quoted(line.kind)).append(", \"preview\": ").append(!line.kind.equals("sticker")).append('}');
            }
            out.append("\n    }");
        }
        out.append(lines.isEmpty() ? "]\n}" : "\n  ]\n}");
        return out.toString();
    }
}
