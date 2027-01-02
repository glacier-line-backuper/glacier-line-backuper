package android.view;
public abstract class ViewGroup extends View {
    public static class LayoutParams {
        public static final int MATCH_PARENT = -1;
        public static final int WRAP_CONTENT = -2;
        public int width;
        public int height;
        public LayoutParams(int width, int height) {}
    }
    public static class MarginLayoutParams extends LayoutParams {
        public int leftMargin;
        public int topMargin;
        public int rightMargin;
        public int bottomMargin;
        public MarginLayoutParams(int width, int height) { super(width, height); }
    }
    public ViewGroup(android.content.Context context) { super(context); }
    public void addView(View child) { throw new RuntimeException("outline"); }
    public void addView(View child, LayoutParams params) { throw new RuntimeException("outline"); }
    public void setClipToPadding(boolean clip) { throw new RuntimeException("outline"); }
    public void removeAllViews() { throw new RuntimeException("outline"); }
    public boolean dispatchTouchEvent(MotionEvent ev) { throw new RuntimeException("outline"); }
}
