package app.glacier.linebackuper;

/** How the reader stands, for the pages: they ask for it every second. */
final class State {
    private static String phase = "idle";
    private static String chat = "";
    private static int done;
    private static int total;
    private static int lines;
    private static String note = "";

    private State() {}

    static synchronized void begin() {
        phase = "waiting";
        chat = "";
        done = 0;
        total = 0;
        lines = 0;
        note = "";
    }

    static synchronized void phase(String now) {
        phase = now;
    }

    static synchronized void note(String now, String why) {
        phase = now;
        note = why;
    }

    static synchronized void chat(String now) {
        chat = now;
    }

    /** So many chats were found in the list so far. */
    static synchronized void seen(int chats) {
        total = chats;
    }

    static synchronized void chatDone() {
        done += 1;
    }

    static synchronized void lines(int now) {
        lines = now;
    }

    static synchronized int lines() {
        return lines;
    }

    static synchronized void end(boolean good, String words) {
        phase = good ? "done" : "failed";
        chat = "";
        note = words;
    }

    /** `allowed`: whether the app may read the screen. */
    static synchronized String json(boolean allowed) {
        boolean nothing = phase.equals("idle") || phase.equals("not_allowed");
        return "{\"phase\": " + Json.quoted(nothing ? allowed ? "idle" : "not_allowed" : phase) + ", \"chat\": " + Json.quoted(chat)
                + ", \"done\": " + done + ", \"total\": " + total + ", \"lines\": " + lines + ", \"note\": " + Json.quoted(note) + "}";
    }
}
