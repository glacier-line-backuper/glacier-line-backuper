package app.glacier.linebackuper;

import java.time.LocalTime;

/**
 * What is to be seen of a message whose row is cut off by the edge of the list: its sender
 * stands at the top of the row, its time at the bottom.
 */
final class Piece {
    int sender;
    String name = "";
    /** What the message says, where the text itself is in view; else null. */
    String said;
    /** What else the part shows of it: what kind of thing it is, or the words on it. */
    String text = "";
    LocalTime time;

    String key() {
        return sender + " <" + name + "> " + said + " | " + text + " | " + time;
    }
}
