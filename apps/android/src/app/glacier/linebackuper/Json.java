package app.glacier.linebackuper;

import java.util.ArrayList;
import java.util.List;

/** As much of JSON as is needed here: numbers are given back as their letters. */
final class Json {
    private final String text;
    private int at;

    Json(String text) {
        this.text = text;
    }

    private char next() {
        while (Character.isWhitespace(text.charAt(at))) {
            at += 1;
        }
        return text.charAt(at);
    }

    private void pass(char wanted) {
        if (next() != wanted) {
            throw new IllegalArgumentException();
        }
        at += 1;
    }

    Object value() {
        char first = next();
        if (first == '{') {
            java.util.Map<String, Object> all = new java.util.HashMap<String, Object>();
            pass('{');
            while (next() != '}') {
                if (!all.isEmpty()) {
                    pass(',');
                }
                String name = word();
                pass(':');
                all.put(name, value());
            }
            pass('}');
            return all;
        } else if (first == '[') {
            List<Object> all = new ArrayList<Object>();
            pass('[');
            while (next() != ']') {
                if (!all.isEmpty()) {
                    pass(',');
                }
                all.add(value());
            }
            pass(']');
            return all;
        } else if (first == '"') {
            return word();
        }
        int from = at;
        while (at < text.length() && ",]} \n".indexOf(text.charAt(at)) < 0) {
            at += 1;
        }
        String bare = text.substring(from, at);
        return bare.equals("null") ? null : bare.equals("true") ? Boolean.TRUE : bare.equals("false") ? Boolean.FALSE : bare;
    }

    private String word() {
        pass('"');
        StringBuilder out = new StringBuilder();
        while (text.charAt(at) != '"') {
            char letter = text.charAt(at++);
            if (letter != '\\') {
                out.append(letter);
                continue;
            }
            char which = text.charAt(at++);
            if (which == 'u') {
                out.append((char) Integer.parseInt(text.substring(at, at + 4), 16));
                at += 4;
            } else {
                int known = "nrtbf".indexOf(which);
                out.append(known >= 0 ? "\n\r\t\b\f".charAt(known) : which);
            }
        }
        at += 1;
        return out.toString();
    }

    /** What a JSON text says, as maps, lists and words. */
    static Object of(String text) {
        return new Json(text).value();
    }

    static int number(java.util.Map<?, ?> all, String name) {
        try {
            return Integer.parseInt(String.valueOf(all.get(name)));
        } catch (NumberFormatException none) {
            return 0;
        }
    }

    static String quoted(String text) {
        StringBuilder out = new StringBuilder();
        quoted(text, out);
        return out.toString();
    }

    /** A text as JSON writes it. */
    static void quoted(String text, StringBuilder out) {
        out.append('"');
        for (int at = 0; at < text.length(); at++) {
            char letter = text.charAt(at);
            switch (letter) {
                case '"': out.append("\\\""); break;
                case '\\': out.append("\\\\"); break;
                case '\n': out.append("\\n"); break;
                case '\r': out.append("\\r"); break;
                case '\t': out.append("\\t"); break;
                default:
                    if (letter < 0x20) {
                        out.append(String.format(java.util.Locale.ROOT, "\\u%04x", (int) letter));
                    } else {
                        out.append(letter);
                    }
            }
        }
        out.append('"');
    }
}
