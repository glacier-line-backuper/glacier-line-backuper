package app.glacier.linebackuper;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.security.SecureRandom;
import java.time.LocalDate;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;

/**
 * Which chats were read and up to where, so that a run reads only what is new. Of titles and
 * messages only a digest is kept, as the backup itself may be encrypted.
 */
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
    /** Goes into every digest, so that a guessed title cannot be looked up. */
    private String salt = "";

    Known(String json) {
        try {
            Map<?, ?> all = (Map<?, ?>) Json.of(json);
            salt = String.valueOf(all.get("salt"));
            for (Map.Entry<?, ?> one : ((Map<?, ?>) all.get("chats")).entrySet()) {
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
            byte[] some = new byte[16];
            new SecureRandom().nextBytes(some);
            salt = letters(some);
        }
        before.putAll(chats);
    }

    private static String letters(byte[] bytes) {
        StringBuilder out = new StringBuilder();
        for (byte one : bytes) {
            out.append(String.format(java.util.Locale.ROOT, "%02x", one & 0xff));
        }
        return out.toString();
    }

    private String digest(String text) {
        try {
            return letters(MessageDigest.getInstance("SHA-256").digest((salt + "\n" + text).getBytes(StandardCharsets.UTF_8)));
        } catch (NoSuchAlgorithmException none) {
            // Every Java has it.
            throw new IllegalStateException(none);
        }
    }

    /** Whether nothing was written in the chat since it was read. */
    boolean unchanged(ChatList.Row row) {
        Chat chat = before.get(digest(row.title));
        // (A row that tells no message or no day tells no change either.)
        return chat != null && !row.last.isEmpty() && row.day != null && chat.rows.contains(digest(row.key()));
    }

    /** The day to read back to; null for all of the chat. */
    LocalDate since(ChatList.Row row) {
        Chat chat = before.get(digest(row.title));
        return chat == null || chat.shared || readNow.contains(digest(row.title)) ? null : chat.to;
    }

    void read(ChatList.Row row, LocalDate to) {
        Chat old = chats.get(digest(row.title));
        Chat chat = new Chat();
        boolean again = !readNow.add(digest(row.title));
        if (old != null && (old.shared || again)) {
            chat.shared = true;
            chat.rows.addAll(old.rows);
        }
        chat.rows.add(digest(row.key()));
        chat.to = to;
        chats.put(digest(row.title), chat);
    }

    /** What was read of it is not in the backup any more. */
    void forget(ChatList.Row row) {
        chats.remove(digest(row.title));
        before.remove(digest(row.title));
    }

    String json() {
        StringBuilder out = new StringBuilder("{\"salt\": ").append(Json.quoted(salt)).append(", \"chats\": {");
        int begin = out.length();
        for (Map.Entry<String, Chat> one : chats.entrySet()) {
            out.append(out.length() == begin ? "\n" : ",\n").append(Json.quoted(one.getKey())).append(": {\"rows\": [");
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
        return out.append("\n}}\n").toString();
    }
}
