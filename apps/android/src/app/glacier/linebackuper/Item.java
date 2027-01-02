package app.glacier.linebackuper;

import java.time.LocalDate;
import java.time.LocalTime;

/** One thing a chat holds: the divider that starts a day, a message, or a line between them. */
final class Item {
    static final int DATE = 0;
    static final int DAY_WITHOUT_YEAR = 1;
    static final int MESSAGE = 2;
    static final int NOTICE = 3;

    /** Who wrote a message: the user, somebody named, or somebody the row does not name. */
    static final int ME = 0;
    static final int NAMED = 1;
    static final int UNNAMED = 2;
    /** Whose it is the row does not tell at all: said to be unknown, never taken for the user's own. */
    static final int UNKNOWN = 3;

    int kind;
    LocalDate date;
    int month;
    int day;
    int sender;
    String name = "";
    String text = "";
    LocalTime time;
    /** Of a message that is a picture: of what kind, and the file of it once it was taken. */
    String pictureKind;
    String picture;

    static Item date(LocalDate date) {
        Item item = new Item();
        item.kind = DATE;
        item.date = date;
        return item;
    }

    static Item dayWithoutYear(int month, int day) {
        Item item = new Item();
        item.kind = DAY_WITHOUT_YEAR;
        item.month = month;
        item.day = day;
        return item;
    }

    static Item message(int sender, String name, String text, LocalTime time) {
        Item item = new Item();
        item.kind = MESSAGE;
        item.sender = sender;
        item.name = name == null ? "" : name;
        item.text = text;
        item.time = time;
        return item;
    }

    static Item notice(String text) {
        Item item = new Item();
        item.kind = NOTICE;
        item.text = text;
        return item;
    }

    /** What the item reads as: rows are told apart and found again by it. */
    String key() {
        switch (kind) {
            case DATE:
                return "day " + date;
            case DAY_WITHOUT_YEAR:
                return "day " + month + "/" + day;
            case MESSAGE:
                return "message " + sender + " <" + name + "> " + time + " " + text;
            default:
                return "notice " + text;
        }
    }
}
