package app.glacier.linebackuper;

import java.time.LocalDate;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.regex.Pattern;

/**
 * LINE's list of chats as it is on screen. There are two of them: in the older one every part has
 * a name; in the newer one, which LINE turns on for one account after another, none has, and the
 * parts are told by where they stand.
 */
final class ChatList {
    private static final String LIST = "chat_list_recycler_view";
    private static final String TAB = "bnb_chat";
    private static final String TABS = "main_tab_container";
    /** How the name of the dot of unread messages ends, where the newer list gives it one. */
    private static final String UNREAD_MARK = "unread_count";
    private static final Pattern MEMBERS = Pattern.compile("^\\([\\d,.]+\\)$");

    /** A chat as its row tells of it. */
    static final class Row {
        String title = "";
        String members = "";
        /** The latest message and the day it came, as far as the row tells. */
        String last = "";
        LocalDate day;
        /** Whether something in it may be unread: such a chat is not opened. */
        boolean unread;
        /** Whether the row shows neither a message nor a time: nothing tells then if it is unread. */
        boolean unsure;
        private boolean timed;
        double y;
        double height;

        /** What tells the row from others, as long as nothing is written in the chat. */
        String key() {
            return title + "\u001f" + members + "\u001f" + last + "\u001f" + day;
        }
    }

    double x;
    double width;
    double top;
    /** Where the bar with the tabs begins, which lies over the list. */
    double bottom;
    final List<Row> rows = new ArrayList<Row>();

    double middle() {
        return x + width / 2.0;
    }

    /**
     * Whether a finger can be put on the middle of this row, and all of the row is in view: one
     * that is cut off may show its time and not the dot under it.
     */
    boolean inReach(Row row) {
        List<Double> heights = new ArrayList<Double>();
        for (Row one : rows) {
            heights.add(one.height);
        }
        Collections.sort(heights);
        if (row.height < heights.get(heights.size() / 2) * 0.95) {
            return false;
        }
        double middle = row.y + row.height / 2.0;
        return middle > top + 8.0 && middle < bottom - 8.0;
    }

    /**
     * Whether the list stands where it stood before a drag over most of it: it is at its end then.
     * LINE lets the list give way a little there, so that it never stops at quite the same place,
     * and new messages change what the rows say.
     */
    boolean standsAs(ChatList before) {
        if (rows.size() != before.rows.size()) {
            return false;
        }
        int same = 0;
        for (int at = 0; at < rows.size(); at++) {
            Row now = rows.get(at);
            Row was = before.rows.get(at);
            same += now.key().equals(was.key()) ? 1 : 0;
            if (!now.title.equals(was.title) || Math.abs(now.y - was.y) > Math.max(now.height, was.height) / 2.0) {
                return false;
            }
        }
        // (Many chats in a row may have one title.)
        return same * 2 >= rows.size();
    }

    /** The list on this screen; null where there is none. */
    static ChatList of(Node screen, LocalDate today) {
        if (screen.named(Phone.MESSAGE_LIST) != null) {
            return null;
        }
        Node named = screen.named(LIST);
        Node list = named != null ? named : unnamed(screen);
        if (list == null) {
            return null;
        }
        ChatList all = new ChatList();
        all.x = list.x;
        all.width = list.width;
        all.top = list.y;
        all.bottom = list.bottom();
        Node tabs = screen.named(TABS);
        if (tabs != null && tabs.y > list.y) {
            all.bottom = Math.min(all.bottom, tabs.y);
        }
        for (Node child : list.children) {
            Row row = named != null ? byNames(child, today) : byPlaces(child, screen.width, today);
            if (row != null) {
                all.rows.add(row);
            }
        }
        return all;
    }

    /** The tab that opens the list, where it is on screen. */
    static boolean hasTab(Node screen) {
        return screen.named(TAB) != null;
    }

    private static Node unnamed(Node screen) {
        // On another tab some other list may look like one of chats.
        Node tab = screen.named(TAB);
        boolean open = false;
        for (Node part : tab == null ? new ArrayList<Node>() : tab.walk()) {
            open |= part.selected;
        }
        if (!open) {
            return null;
        }
        Node best = null;
        int most = 0;
        for (Node node : screen.walk()) {
            int rows = 0;
            for (Node child : node.children) {
                // (A title alone may be of any list.)
                Row row = byPlaces(child, screen.width, LocalDate.MIN);
                rows += row == null || !row.timed ? 0 : 1;
            }
            if (rows > most) {
                most = rows;
                best = node;
            }
        }
        return best;
    }

    private static LocalDate day(String said, LocalDate today) {
        Item day = today.equals(LocalDate.MIN) ? null : Parse.day(said, today);
        if (day == null) {
            return null;
        }
        return day.kind == Item.DATE ? day.date : Parse.latestNotAfter(day.month, day.day, today);
    }

    private static Row byNames(Node node, LocalDate today) {
        Row row = new Row();
        row.y = node.y;
        row.height = node.height;
        for (Node part : node.walk()) {
            if (part.id.equals("unread_message_count") || part.id.endsWith(UNREAD_MARK)) {
                row.unread = true;
            } else if (part.text.isEmpty()) {
                continue;
            } else if (part.id.equals("name")) {
                row.title = part.text;
            } else if (part.id.equals("member_count")) {
                row.members = part.text;
            } else if (part.id.equals("last_message")) {
                row.last = part.text;
            } else if (part.id.equals("date")) {
                row.timed = true;
                row.day = day(part.text, today);
            }
        }
        row.unsure = !row.timed && row.last.isEmpty();
        return row.title.isEmpty() ? null : row;
    }

    /**
     * On the left the title, with the number of members after it, over the latest message; on the
     * right when that came, over the number of the unread ones. A chat
     * without a latest message has neither that nor a time. Null for what is no such row.
     */
    private static Row byPlaces(Node node, double wide, LocalDate today) {
        if (wide <= 0.0 || node.width < wide * 0.9 || !node.id.isEmpty()) {
            return null;
        }
        double right = node.x + node.width;
        Node when = null;
        Node title = null;
        for (Node part : node.children) {
            if (!part.isText() || part.text.isEmpty() || !part.id.isEmpty()) {
                continue;
            }
            if (part.x + part.width > right - wide * 0.06) {
                when = when == null || part.y < when.y ? part : when;
            } else if (part.x > node.x + wide * 0.1) {
                double by = title == null ? -1.0 : Math.round(part.x / 8.0) - Math.round(title.x / 8.0);
                title = by < 0.0 || by == 0.0 && part.y < title.y ? part : title;
            }
        }
        if (title == null) {
            return null;
        }
        Row row = new Row();
        row.y = node.y;
        row.height = node.height;
        row.title = title.text;
        row.timed = when != null;
        row.day = when == null ? null : day(when.text, today);
        double under = when == null ? node.y : when.y;
        for (Node part : node.walk()) {
            // (Also what lies inside another part.)
            row.unread |= part.id.endsWith(UNREAD_MARK);
        }
        for (Node part : node.children) {
            if (part == title || part == when) {
                continue;
            }
            boolean text = part.isText() && !part.text.isEmpty();
            // Whatever stands under the time is taken for the sign of something unread: a chat
            // that is left alone without need is read another time, one that is opened is marked
            // as read.
            if (part.x + part.width > right - wide * 0.06 && part.y >= under) {
                row.unread = true;
            } else if (text && part.y < title.bottom() - 4.0 && MEMBERS.matcher(part.text.trim()).matches()) {
                row.members = part.text;
            } else if (text && part.y >= title.bottom() - 4.0) {
                row.last = part.text;
            }
        }
        row.unsure = !row.timed && row.last.isEmpty();
        return row;
    }
}
