package app.glacier.linebackuper;

import java.time.LocalDate;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;

/** Which chats were read and up to where, so that a run reads only what is new. */
final class Known {
    private static final class Chat {
        /** What the rows of the chats of this title said when they were read. */
        final Set<String> rows = new TreeSet<String>();
        /** The last day that was read. */
        LocalDate to;
        /** Several chats have this title: then the title alone does not tell up to where. */
        boolean shared;
    }

    private final Map<String, Chat> chats = new HashMap<String, Chat>();
    /** How they stood when the run began. */
    private final Map<String, Chat> before = new HashMap<String, Chat>();
    private final Set<String> readNow = new HashSet<String>();

    Known(String json) {
        try {
            for (Map.Entry<?, ?> one : ((Map<?, ?>) Json.of(json)).entrySet()) {
                Map<?, ?> told = (Map<?, ?>) one.getValue();
                Chat chat = new Chat();
                for (Object row : (List<?>) told.get("rows")) {
                    chat.rows.add((String) row);
                }
                chat.to = told.get("to") == null ? null : LocalDate.parse((String) told.get("to"));
                chat.shared = Boolean.TRUE.equals(told.get("shared"));
                chats.put((String) one.getKey(), chat);
            }
        } catch (RuntimeException none) {
            // Nothing is known, or nothing that is understood: every chat is read as a whole.
            chats.clear();
        }
        before.putAll(chats);
    }

    /** Whether nothing was written in the chat since it was read. */
    boolean unchanged(ChatList.Row row) {
        Chat chat = before.get(row.title);
        // (A row that tells no message or no day tells no change either.)
        return chat != null && !row.last.isEmpty() && row.day != null && chat.rows.contains(row.key());
    }

    /** The day to read back to; null for all of the chat. */
    LocalDate since(ChatList.Row row) {
        Chat chat = before.get(row.title);
        return chat == null || chat.shared || readNow.contains(row.title) ? null : chat.to;
    }

    void read(ChatList.Row row, LocalDate to) {
        Chat old = chats.get(row.title);
        Chat chat = new Chat();
        boolean again = !readNow.add(row.title);
        if (old != null && (old.shared || again)) {
            chat.shared = true;
            chat.rows.addAll(old.rows);
        }
        chat.rows.add(row.key());
        chat.to = to;
        chats.put(row.title, chat);
    }

    /** What was read of it is not in the backup any more. */
    void forget(ChatList.Row row) {
        chats.remove(row.title);
        before.remove(row.title);
    }

    String json() {
        StringBuilder out = new StringBuilder("{");
        for (Map.Entry<String, Chat> one : chats.entrySet()) {
            out.append(out.length() == 1 ? "\n" : ",\n").append(Json.quoted(one.getKey())).append(": {\"rows\": [");
            boolean first = true;
            for (String row : one.getValue().rows) {
                out.append(first ? "" : ", ").append(Json.quoted(row));
                first = false;
            }
            out.append("], \"shared\": ").append(one.getValue().shared);
            if (one.getValue().to != null) {
                out.append(", \"to\": ").append(Json.quoted(one.getValue().to.toString()));
            }
            out.append('}');
        }
        return out.append("\n}\n").toString();
    }
}
