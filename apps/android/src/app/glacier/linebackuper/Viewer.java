package app.glacier.linebackuper;

import java.util.List;

/** LINE's screen with one photo on it, as large as the phone is wide. */
final class Viewer {
    /** The room in which none of LINE's own buttons lies over the photo. */
    double x;
    double y;
    double width;
    double height;
    /** How many times as high as wide a photo in the middle may be. */
    double high;
    /** Whether LINE is still fetching it. */
    boolean waits;

    /**
     * The room on this screen: the buttons stand in rows over and under the middle. `top` is how
     * far down something of this app lies over the screen. Null where no photo is shown.
     */
    static Viewer of(Node screen, double top) {
        List<Node> all = screen.walk();
        int at = 0;
        while (at < all.size() && !(all.get(at).id.equals("zoom_image_view") && all.get(at).height > 0.0)) {
            at += 1;
        }
        if (at == all.size()) {
            return null;
        }
        Node photo = all.get(at);
        double middle = photo.y + photo.height / 2.0;
        double from = Math.max(photo.y, top);
        double to = photo.bottom();
        Viewer room = new Viewer();
        for (Node over : all) {
            room.waits |= over.cls.contains("ProgressBar");
        }
        for (Node over : all.subList(at + 1, all.size())) {
            boolean apart = over.x >= photo.x + photo.width || over.x + over.width <= photo.x
                    || over.y >= photo.bottom() || over.bottom() <= photo.y;
            // (The shade under the lower buttons lets the photo through.)
            if (apart || over.id.contains("dim_background")) {
                continue;
            }
            if (over.y > middle) {
                to = Math.min(to, over.y);
            } else if (over.bottom() < middle) {
                from = Math.max(from, over.bottom());
            } else if (over.children.isEmpty()) {
                return null;
            }
        }
        room.x = photo.x;
        room.y = from;
        room.width = photo.width;
        room.height = to - from;
        room.high = 2.0 * Math.min(middle - from, to - middle) / photo.width;
        return room;
    }

    /** What is not black of a picture `wide` dots wide: left, top, width, height; null for nothing. */
    static int[] onBlack(int[] dots, int wide) {
        int left = wide;
        int right = 0;
        int top = dots.length;
        int bottom = 0;
        for (int at = 0; at < dots.length; at++) {
            int dot = dots[at];
            if ((dot >> 16 & 0xff) > 6 || (dot >> 8 & 0xff) > 6 || (dot & 0xff) > 6) {
                left = Math.min(left, at % wide);
                right = Math.max(right, at % wide + 1);
                top = Math.min(top, at / wide);
                bottom = Math.max(bottom, at / wide + 1);
            }
        }
        return right <= left ? null : new int[] {left, top, right - left, bottom - top};
    }
}
