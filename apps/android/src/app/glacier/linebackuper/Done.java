package app.glacier.linebackuper;

import java.util.ArrayList;
import java.util.List;

/**
 * The chats a run is through with. What a row says changes as soon as something is written in the
 * chat, also while the run goes on, so that a busy chat must not be taken for another one each
 * time; yet two chats may have the same title.
 */
final class Done {
    private final List<ChatList.Row> rows = new ArrayList<ChatList.Row>();

    int count() {
        return rows.size();
    }

    /** Whether this row of the list is of a chat the run was not at; from then on it is not. */
    boolean isNew(ChatList list, ChatList.Row row) {
        int had = 0;
        boolean older = true;
        for (ChatList.Row one : rows) {
            if (!one.title.equals(row.title)) {
                continue;
            }
            if (one.key().equals(row.key())) {
                return false;
            }
            had += 1;
            older &= one.day != null && row.day != null && row.day.isBefore(one.day);
        }
        int shown = 0;
        for (ChatList.Row one : list.rows) {
            shown += one.title.equals(row.title) ? 1 : 0;
        }
        // The latest message of a chat only gets newer: an older one is of another chat, as are
        // more rows at a time than there were chats. One that is missed is read by the next run.
        if (had > 0 && !older && shown <= had) {
            return false;
        }
        rows.add(row);
        return true;
    }
}
