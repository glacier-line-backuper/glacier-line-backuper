package android.widget;
public class LinearLayout extends android.view.ViewGroup {
    public static class LayoutParams extends android.view.ViewGroup.MarginLayoutParams {
        public float weight;
        public int gravity;
        public LayoutParams(int width, int height) { super(width, height); }
        public LayoutParams(int width, int height, float weight) { super(width, height); }
    }
    public LinearLayout(android.content.Context context) { super(context); }
    public void setOrientation(int orientation) { throw new RuntimeException("outline"); }
    public void setBaselineAligned(boolean aligned) { throw new RuntimeException("outline"); }
    public void setGravity(int gravity) { throw new RuntimeException("outline"); }
}
