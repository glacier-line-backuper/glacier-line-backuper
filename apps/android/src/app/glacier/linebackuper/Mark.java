package app.glacier.linebackuper;

/**
 * The mark of unread messages, seen in the picture of a chat's row. LINE's elements tell of it as
 * well; where LINE names its parts anew they do so no more, without any error, and a chat that is
 * opened then is marked as read. The same as `unread.rs` of the reader for computers.
 */
final class Mark {
    /** The part of a row the mark is in: at its right end, below the time. */
    static final double FROM_LEFT = 0.87;
    static final double FROM_TOP = 0.40;
    /** How far apart red, green and blue are at least where it is coloured: all else there is grey. */
    private static final int COLOURED = 60;
    /** How much there is of it at least, by the height of the row squared. */
    private static final double LEAST = 0.01;

    private Mark() {
    }

    /** Whether it is in the dots of that part, which are so many across, of a row so high. */
    static boolean in(int[] dots, int across, double high) {
        int down = across == 0 ? 0 : dots.length / across;
        boolean[] open = new boolean[across * down];
        for (int at = 0; at < open.length; at++) {
            int red = dots[at] >> 16 & 0xff;
            int green = dots[at] >> 8 & 0xff;
            int blue = dots[at] & 0xff;
            open[at] = Math.max(red, Math.max(green, blue)) - Math.min(red, Math.min(green, blue)) > COLOURED;
        }
        int[] next = new int[open.length];
        for (int from = 0; from < open.length; from++) {
            if (!open[from]) {
                continue;
            }
            // All that hangs together with it.
            open[from] = false;
            next[0] = from;
            int found = 1;
            int first = down;
            int last = 0;
            for (int seen = 0; seen < found; seen++) {
                int at = next[seen];
                int x = at % across;
                int y = at / across;
                first = Math.min(first, y);
                last = Math.max(last, y);
                int[] around = {x > 0 ? at - 1 : -1, x + 1 < across ? at + 1 : -1, at - across, at + across};
                for (int one : around) {
                    if (one >= 0 && one < open.length && open[one]) {
                        open[one] = false;
                        next[found++] = one;
                    }
                }
            }
            // (What goes on above or below is no mark but something that lies over the row.)
            if (found >= LEAST * high * high && first > 0 && last + 1 < down) {
                return true;
            }
        }
        return false;
    }
}
