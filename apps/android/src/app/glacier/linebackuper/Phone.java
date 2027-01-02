package app.glacier.linebackuper;

import java.time.LocalDate;
import java.time.LocalTime;
import java.util.ArrayList;
import java.util.List;

/**
 * LINE on a phone: every element is named by the app (`chat_ui_row_timestamp`), so a row is
 * taken apart by those names, not by where things are or by the language of the interface.
 */
final class Phone {
    static final String MESSAGE_LIST = "chathistory_message_list";
    static final String CHAT_TITLE = "header_title";

    /** One thing a row of the message list shows. */
    static final class Found {
        double y;
        double height;
        Item item;
        /** For a message: what of it is to be seen, also where only a part of its row is in view. */
        Piece piece;
        /** The picture the row shows, where it shows one. */
        Node picture;
    }

    /** Whether LINE shows the picture at this place larger once it is touched: a photo sent alone. */
    static boolean opens(Node place) {
        return place.id.equals("chat_ui_row_image");
    }

    /**
     * What LINE draws over its list: an announcement, an advertisement, a button. What holds other
     * elements shows nothing itself, and a layer as large as the list is mostly empty.
     */
    static List<Node> over(Node screen, Node list) {
        List<Node> all = screen.walk();
        List<Node> found = new ArrayList<Node>();
        for (Node one : all.subList(all.indexOf(list) + list.walk().size(), all.size())) {
            boolean same = one.x == list.x && one.y == list.y && one.width == list.width && one.height == list.height;
            if (one.children.isEmpty() && !same && shared(one, list) > 0.0) {
                found.add(one);
            }
        }
        return found;
    }

    private static double shared(Node one, Node other) {
        double wide = Math.min(one.x + one.width, other.x + other.width) - Math.max(one.x, other.x);
        double high = Math.min(one.bottom(), other.bottom()) - Math.max(one.y, other.y);
        return Math.max(0.0, wide) * Math.max(0.0, high);
    }

    /** The part of the list's height from its top in which nothing is ever touched. */
    static final double NOT_TOUCHED = 0.27;

    /**
     * Where a photo may be touched to open it: in its middle, or lower where that is near the top
     * of the list. There LINE shows advertisements, which may come back at any moment, also
     * between a look and the touch. NaN where there is no such place.
     */
    static double touchable(Node place, double listY, double listHeight) {
        double y = Math.max(place.y + place.height / 2.0, listY + listHeight * NOT_TOUCHED);
        return y <= Math.min(place.bottom() - 16.0, listY + listHeight * 0.93) ? y : Double.NaN;
    }

    /** How much of a picture lies under those, from 0 to 1. */
    static double hidden(Node place, List<Node> over) {
        double under = 0.0;
        for (Node one : over) {
            under += shared(one, place);
        }
        return Math.min(1.0, under / Math.max(1.0, place.width * place.height));
    }

    /** What a part of a row is a picture of; null for every other part. */
    private static String pictureKind(String id) {
        return id.equals("chat_ui_row_sticker_view") ? "sticker"
                : id.equals("chat_ui_row_image") || id.equals("chathistory_row_msg_grid_image_root") ? "image"
                : id.equals("chat_ui_row_video_thumbnail") ? "video" : null;
    }

    private Phone() {}

    private static String valueOf(List<Node> all, String id) {
        for (Node node : all) {
            if (node.id.equals(id) && !node.text.isEmpty()) {
                return node.text;
            }
        }
        return null;
    }

    private static boolean has(List<Node> all, String part) {
        for (Node node : all) {
            if (node.id.contains(part)) {
                return true;
            }
        }
        return false;
    }

    /** What stands in for a message without words, named as LINE's own text export names it. */
    private static String kindOf(List<Node> all) {
        // Several photos sent at once are one message on screen, and a line each in LINE's export.
        if (has(all, "grid_image")) {
            return "[照片（多張）]";
        } else if (has(all, "sticker")) {
            return "[貼圖]";
        } else if (has(all, "row_image") || has(all, "image_balloon")) {
            return "[照片]";
        } else if (has(all, "video") && !has(all, "link_preview")) {
            return "[影片]";
        } else if (has(all, "audio") || has(all, "voice")) {
            return "[語音訊息]";
        } else if (has(all, "file")) {
            return "[檔案]";
        }
        return null;
    }

    /** Ids whose text is about the message, not part of it. */
    private static boolean aboutTheMessage(String id) {
        return id.equals("chat_ui_row_timestamp")
                || id.equals("chat_ui_row_read_count")
                || id.equals("chat_ui_row_sender")
                || id.equals("chat_ui_sender_name")
                || id.equals("chat_ui_content_text")
                || id.equals("chat_ui_reaction_count_view")
                || id.equals("count_text")
                || id.contains("reaction")
                || id.contains("edited");
    }

    /** Every text of the row that belongs to the message itself, top to bottom. */
    private static String wordsOf(List<Node> all) {
        StringBuilder words = new StringBuilder();
        for (Node node : all) {
            if (!node.text.isEmpty() && !aboutTheMessage(node.id)) {
                if (words.length() > 0) {
                    words.append('\n');
                }
                words.append(node.text);
            }
        }
        return words.toString();
    }

    /** Names in brackets, one after the other, at the end of what LINE says of a picture. */
    private static final java.util.regex.Pattern SMALL_PICTURES =
            java.util.regex.Pattern.compile("((?:\\((?:[^()]|\\([^()]*\\))+\\))+)[.。]?\\s*$");

    /**
     * The words of a message. One of nothing but LINE's own small pictures has none on screen:
     * the pictures are shown large, and each tells all of their names, written as LINE's export
     * writes them.
     */
    private static String saidIn(List<Node> all) {
        String said = valueOf(all, "chat_ui_message_text");
        if (said != null) {
            return said;
        }
        for (Node node : all) {
            if (node.id.contains("sticon_image")) {
                java.util.regex.Matcher names = SMALL_PICTURES.matcher(node.label);
                return names.find() ? names.group(1) : null;
            }
        }
        return null;
    }

    private static String textOf(List<Node> all) {
        String said = saidIn(all);
        if (said != null) {
            return said;
        }
        String kind = kindOf(all);
        String words = wordsOf(all);
        if (kind != null) {
            // A file is named by LINE's export as well.
            return kind.equals("[檔案]") && !words.isEmpty() ? kind + " " + words : kind;
        }
        return words.isEmpty() ? Parse.MEDIA_PLACEHOLDER : words;
    }

    private static Node first(List<Node> all, String id) {
        for (Node part : all) {
            if (part.id.equals(id)) {
                return part;
            }
        }
        return null;
    }

    /**
     * Whose a message without a name is, by which side it is on. Where nothing tells the side it
     * is nobody's: a wrong name that nobody notices is worse than none. Told by the parts of the
     * row alone: on a tablet the chat takes only a part of the screen, beside the list of chats,
     * so where a bubble is on the screen says nothing.
     */
    private static int sideOf(Node row, List<Node> all) {
        if (first(all, "chat_ui_row_thumbnail") != null) {
            return Item.UNNAMED;
        }
        // Only the user's own messages say who has read them.
        if (first(all, "chat_ui_row_read_count") != null) {
            return Item.ME;
        }
        Node bubble = first(all, "chat_ui_row_message_layout");
        if (bubble == null) {
            return Item.UNKNOWN;
        }
        // The time stands towards the middle: before a message of the user's own, after one of
        // somebody else. A wide message begins at the left whoever wrote it.
        Node time = first(all, "chat_ui_row_timestamp");
        if (time != null && time.width > 0.0) {
            if (time.x + time.width <= bubble.x) {
                return Item.ME;
            }
            if (time.x >= bubble.x + bubble.width) {
                return Item.UNNAMED;
            }
        }
        // The time is under the message or out of view: then by the side it stands nearer to.
        double left = bubble.x - row.x;
        double right = row.x + row.width - (bubble.x + bubble.width);
        if (Math.abs(left - right) < row.width * 0.01) {
            return Item.UNKNOWN;
        }
        return left < right ? Item.UNNAMED : Item.ME;
    }

    private static Found message(Node node) {
        List<Node> all = node.walk();
        Found found = new Found();
        found.y = node.y;
        found.height = node.height;
        String system = valueOf(all, "chat_ui_row_system_msg_text");
        if (system != null) {
            found.item = Item.notice(system);
            return found;
        }
        String stamp = valueOf(all, "chat_ui_row_timestamp");
        LocalTime time = stamp == null ? null : Parse.clock(stamp);
        // Who sent it, as far as the row shows.
        int sender;
        String name = valueOf(all, "chat_ui_row_sender");
        boolean ofAMessage = false;
        if (name != null) {
            sender = Item.NAMED;
        } else {
            sender = sideOf(node, all);
        }
        // A row with the picture of its sender or a bubble is a message, whether its time is in
        // view or not.
        for (Node part : all) {
            if (part.id.equals("chat_ui_row_message_layout")
                    || part.id.equals("chat_ui_row_thumbnail")
                    || part.id.equals("chat_ui_row_timestamp")) {
                ofAMessage = true;
            }
        }
        String text = textOf(all);
        if (ofAMessage) {
            Piece piece = new Piece();
            piece.sender = sender;
            piece.name = name == null ? "" : name;
            piece.said = saidIn(all);
            piece.text = text;
            piece.time = time;
            found.piece = piece;
        }
        if (time == null) {
            // Not a message: a line LINE puts between them. Or one whose time is out of view,
            // which `piece` tells of.
            String words = wordsOf(all);
            if (words.isEmpty() && found.piece == null) {
                return null;
            }
            found.item = Item.notice(words);
            return found;
        }
        found.item = Item.message(sender, name, text, time);
        for (Node part : all) {
            String kind = pictureKind(part.id);
            if (kind != null && part.width > 0.0 && part.height > 0.0) {
                found.item.pictureKind = kind;
                found.picture = part;
                break;
            }
        }
        return found;
    }

    /** Whether this is a row of the phone's message list, whatever is in view of it. */
    static boolean isRow(Node row) {
        for (Node node : row.walk()) {
            if (node.id.startsWith("chat_ui_")) {
                return true;
            }
        }
        return false;
    }

    /**
     * A day or a time this row shows in words that are not understood; null if there is none.
     * Without the day what stands under it would be put under the day before, and a message
     * without its time be left out.
     */
    static String strangeWords(Node row, LocalDate today) {
        for (Node node : row.walk()) {
            if (node.id.equals("chat_ui_row_date_indicator")) {
                for (Node inner : node.walk()) {
                    if (!inner.text.isEmpty()) {
                        if (Parse.day(inner.text, today) == null) {
                            return inner.text;
                        }
                        break;
                    }
                }
            } else if (node.id.equals("chat_ui_row_timestamp") && Parse.clock(node.text) == null) {
                // (Only what holds a figure is a time: a message on its way may say so there.)
                for (int at = 0; at < node.text.length(); at++) {
                    if (Character.isDigit(node.text.charAt(at))) {
                        return node.text;
                    }
                }
            }
        }
        return null;
    }

    /** Take one row of the message list apart. A row may hold a day divider and a message. */
    static List<Found> entries(Node row, LocalDate today) {
        List<Found> found = new ArrayList<Found>();
        for (Node node : row.walk()) {
            if (node.id.equals("chat_ui_row_date_indicator")) {
                String text = null;
                for (Node inner : node.walk()) {
                    if (!inner.text.isEmpty()) {
                        text = inner.text;
                        break;
                    }
                }
                Item item = text == null ? null : Parse.day(text, today);
                if (item != null) {
                    Found day = new Found();
                    day.y = node.y;
                    day.height = node.height;
                    day.item = item;
                    found.add(day);
                }
            } else if (node.id.equals("chat_ui_row_swipeable_framelayout")) {
                Found one = message(node);
                if (one != null) {
                    found.add(one);
                }
            }
        }
        return found;
    }
}
