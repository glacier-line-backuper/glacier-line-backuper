package app.glacier.linebackuper;

import java.util.ArrayList;
import java.util.List;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Android's layout dump (`uiautomator dump`) as the tree the app reads: for tests on saved screens. */
final class XmlDump {
    private static final Pattern TAG = Pattern.compile("<(/?)node\\b([^>]*?)(/?)>");
    private static final Pattern ATTRIBUTE = Pattern.compile("([\\w:-]+)=\"([^\"]*)\"");
    private static final Pattern BOUNDS = Pattern.compile("\\[(-?\\d+),(-?\\d+)\\]\\[(-?\\d+),(-?\\d+)\\]");

    private XmlDump() {}

    private static String unescape(String text) {
        return text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"")
                .replace("&apos;", "'").replace("&#10;", "\n").replace("&#13;", "").replace("&amp;", "&");
    }

    static Node parse(String xml) {
        List<Node> stack = new ArrayList<Node>();
        Node root = new Node();
        stack.add(root);
        Matcher tag = TAG.matcher(xml);
        while (tag.find()) {
            if (tag.group(1).equals("/")) {
                if (stack.size() > 1) {
                    stack.remove(stack.size() - 1);
                }
                continue;
            }
            Node node = new Node();
            Matcher attribute = ATTRIBUTE.matcher(tag.group(2));
            while (attribute.find()) {
                String name = attribute.group(1);
                String value = attribute.group(2);
                if (name.equals("class")) {
                    node.cls = value;
                } else if (name.equals("text")) {
                    node.text = unescape(value);
                } else if (name.equals("content-desc")) {
                    node.label = unescape(value);
                } else if (name.equals("resource-id")) {
                    node.id = value.substring(value.lastIndexOf('/') + 1);
                } else if (name.equals("bounds")) {
                    Matcher b = BOUNDS.matcher(value);
                    if (b.find()) {
                        node.x = Double.parseDouble(b.group(1));
                        node.y = Double.parseDouble(b.group(2));
                        node.width = Double.parseDouble(b.group(3)) - node.x;
                        node.height = Double.parseDouble(b.group(4)) - node.y;
                    }
                }
            }
            stack.get(stack.size() - 1).children.add(node);
            if (!tag.group(3).equals("/")) {
                stack.add(node);
            }
        }
        // The screen is as large as what is on it.
        if (!root.children.isEmpty()) {
            Node first = root.children.get(0);
            root.x = first.x;
            root.y = first.y;
            root.width = first.width;
            root.height = first.height;
        }
        return root;
    }
}
