package app.glacier.linebackuper;

import java.util.ArrayList;
import java.util.List;

/** One element of the screen, as Android describes it. */
final class Node {
    String cls = "";
    /** The name the app gives the element, without the name of the app before it. */
    String id = "";
    String text = "";
    /** What the app says of it to those who do not see it: of a picture, what it shows. */
    String label = "";
    /** Of a tab: whether it is the one that is open. */
    boolean selected;
    double x;
    double y;
    double width;
    double height;
    final List<Node> children = new ArrayList<Node>();

    double bottom() {
        return y + height;
    }

    boolean isText() {
        return cls.contains("TextView");
    }

    /** This element and everything below it, parents before children. */
    List<Node> walk() {
        List<Node> found = new ArrayList<Node>();
        walk(found);
        return found;
    }

    private void walk(List<Node> found) {
        found.add(this);
        for (Node child : children) {
            child.walk(found);
        }
    }

    Node named(String name) {
        for (Node node : walk()) {
            if (node.id.equals(name)) {
                return node;
            }
        }
        return null;
    }
}
