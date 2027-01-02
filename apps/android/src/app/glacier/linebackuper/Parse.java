package app.glacier.linebackuper;

import java.time.DateTimeException;
import java.time.LocalDate;
import java.time.LocalTime;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** The times and days LINE writes beside and between messages. */
final class Parse {
    /** What stands in for a photo, sticker or file whose row holds no text. */
    static final String MEDIA_PLACEHOLDER = "[照片、貼圖或檔案]";

    private static final Pattern DATE = Pattern.compile(
            "^(?<y>20\\d{2})\\s?[年/.\\-]\\s?(?<m>\\d{1,2})\\s?[月/.\\-]\\s?(?<d>\\d{1,2})日?(?:\\s*[(（]?.{1,4}[)）]?)?$");
    private static final Pattern DATE_EN = Pattern.compile(
            "^(?:[A-Za-z]{3,9},?\\s+)?(?<mon>[A-Za-z]{3,9})\\.?\\s+(?<d>\\d{1,2}),?\\s+(?<y>20\\d{2})$");
    private static final Pattern CLOCK = Pattern.compile(
            "^(?:(?<pre>上午|下午|午前|午後|AM|PM|am|pm) ?)?(?<h>\\d{1,2}):(?<min>\\d{2})(?: ?(?<post>AM|PM|am|pm))?$");
    private static final Pattern MONTH_DAY = Pattern.compile(
            "^(?<m>\\d{1,2})\\s?[月/.]\\s?(?<d>\\d{1,2})日?(?:\\s*[(（]?[^\\d\\s]{1,4}[)）]?)?$");
    private static final Pattern MONTH_DAY_EN = Pattern.compile(
            "^(?:[A-Za-z]{3,9},?\\s+)?(?<mon>[A-Za-z]{3,9})\\.?\\s+(?<d>\\d{1,2})$");
    /** English where the day comes before the month: `Thu, 24 Dec`. */
    private static final Pattern DAY_MONTH_EN = Pattern.compile(
            "^(?:[A-Za-z]{3,9},?\\s+)?(?<d>\\d{1,2})\\s+(?<mon>[A-Za-z]{3,9})\\.?(?:,?\\s+(?<y>20\\d{2}))?$");
    /** Thai, with or without a year, which may be counted the Thai way (543 more). */
    private static final Pattern DAY_MONTH_TH = Pattern.compile(
            "^(?:[^\\d\\s]+\\s+)?(?<d>\\d{1,2})\\s+(?<mon>[\u0e00-\u0e7f.]+)(?:\\s+(?<y>2[05]\\d{2}))?$");
    private static final String[][] THAI_MONTHS = {
        {"ม.ค.", "มกราคม"}, {"ก.พ.", "กุมภาพันธ์"}, {"มี.ค.", "มีนาคม"}, {"เม.ย.", "เมษายน"},
        {"พ.ค.", "พฤษภาคม"}, {"มิ.ย.", "มิถุนายน"}, {"ก.ค.", "กรกฎาคม"}, {"ส.ค.", "สิงหาคม"},
        {"ก.ย.", "กันยายน"}, {"ต.ค.", "ตุลาคม"}, {"พ.ย.", "พฤศจิกายน"}, {"ธ.ค.", "ธันวาคม"}
    };
    private static final String[] MONTHS = {
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"
    };

    private Parse() {}

    private static LocalDate ymd(int year, int month, int day) {
        try {
            return LocalDate.of(year, month, day);
        } catch (DateTimeException none) {
            return null;
        }
    }

    private static int monthByName(String name) {
        String lower = name.toLowerCase(java.util.Locale.ROOT);
        for (int at = 0; at < MONTHS.length; at++) {
            if (lower.startsWith(MONTHS[at])) {
                return at + 1;
            }
        }
        return 0;
    }

    private static int thaiMonth(String name) {
        for (int at = 0; at < THAI_MONTHS.length; at++) {
            if (name.equals(THAI_MONTHS[at][0]) || name.equals(THAI_MONTHS[at][1])) {
                return at + 1;
            }
        }
        return 0;
    }

    /** The forms in which the month comes after the day; null if this is none of them. */
    private static Item dayThenMonth(String text) {
        Matcher found = DAY_MONTH_EN.matcher(text);
        int month;
        if (found.matches()) {
            month = monthByName(found.group("mon"));
        } else {
            found = DAY_MONTH_TH.matcher(text);
            if (!found.matches()) {
                return null;
            }
            month = thaiMonth(found.group("mon"));
        }
        int day = Integer.parseInt(found.group("d"));
        if (found.group("y") == null) {
            return ymd(2024, month, day) == null ? null : Item.dayWithoutYear(month, day);
        }
        int year = Integer.parseInt(found.group("y"));
        LocalDate date = ymd(year > 2400 ? year - 543 : year, month, day);
        return date == null ? null : Item.date(date);
    }

    /** Spaces of every kind become plain ones: phones put narrow and non-breaking ones into times. */
    static String plainSpaces(String text) {
        StringBuilder plain = new StringBuilder();
        for (int at = 0; at < text.length(); at++) {
            char letter = text.charAt(at);
            plain.append(Character.isWhitespace(letter) || letter == '\u202f' || letter == '\u00a0' ? ' ' : letter);
        }
        return plain.toString().trim();
    }

    static LocalDate date(String text) {
        text = text.trim();
        Matcher found = DATE.matcher(text);
        if (found.matches()) {
            return ymd(Integer.parseInt(found.group("y")), Integer.parseInt(found.group("m")),
                    Integer.parseInt(found.group("d")));
        }
        found = DATE_EN.matcher(text);
        if (found.matches()) {
            return ymd(Integer.parseInt(found.group("y")), monthByName(found.group("mon")),
                    Integer.parseInt(found.group("d")));
        }
        return null;
    }

    /** A time standing alone, as a phone shows it next to a message. */
    static LocalTime clock(String text) {
        text = plainSpaces(text);
        // Thai has a word for the hour after the time: `13:46 น.`.
        if (text.endsWith("น.")) {
            text = text.substring(0, text.length() - 2).trim();
        }
        Matcher found = CLOCK.matcher(text);
        if (!found.matches()) {
            return null;
        }
        int hour = Integer.parseInt(found.group("h"));
        int minute = Integer.parseInt(found.group("min"));
        String half = found.group("pre") != null ? found.group("pre") : found.group("post");
        if (half != null) {
            if (half.equals("上午") || half.equals("午前") || half.equalsIgnoreCase("am")) {
                hour %= 12;
            } else {
                hour = hour % 12 + 12;
            }
        }
        if (hour > 23 || minute > 59) {
            return null;
        }
        return LocalTime.of(hour, minute);
    }

    /**
     * A day as a phone words it: in full, as today or yesterday, as a bare time (which means
     * today), or without its year.
     */
    static Item day(String raw, LocalDate today) {
        String text = plainSpaces(raw);
        LocalDate full = date(text);
        if (full != null) {
            return Item.date(full);
        }
        String lower = text.toLowerCase(java.util.Locale.ROOT);
        if (lower.equals("today") || lower.equals("今天") || lower.equals("今日") || lower.equals("วันนี้")) {
            return Item.date(today);
        }
        if (lower.equals("yesterday") || lower.equals("昨天") || lower.equals("昨日") || lower.equals("เมื่อวาน")) {
            return Item.date(today.minusDays(1));
        }
        if (clock(text) != null) {
            return Item.date(today);
        }
        Item turned = dayThenMonth(text);
        if (turned != null) {
            return turned;
        }
        Matcher found = MONTH_DAY.matcher(text);
        int month;
        int day;
        if (found.matches()) {
            month = Integer.parseInt(found.group("m"));
            day = Integer.parseInt(found.group("d"));
        } else {
            found = MONTH_DAY_EN.matcher(text);
            if (!found.matches()) {
                return null;
            }
            month = monthByName(found.group("mon"));
            day = Integer.parseInt(found.group("d"));
        }
        // A leap year, so that the 29th of February is a day.
        return ymd(2024, month, day) == null ? null : Item.dayWithoutYear(month, day);
    }

    /** The latest day with this month and day that is not after `limit`. */
    static LocalDate latestNotAfter(int month, int day, LocalDate limit) {
        for (int back = 0; back < 8; back++) {
            LocalDate date = ymd(limit.getYear() - back, month, day);
            if (date != null && !date.isAfter(limit)) {
                return date;
            }
        }
        return null;
    }
}
