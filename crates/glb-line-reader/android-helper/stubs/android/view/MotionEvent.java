package android.view;
public class MotionEvent extends InputEvent {
    public static final int ACTION_DOWN = 0;
    public static final int ACTION_UP = 1;
    public static final int ACTION_MOVE = 2;
    public static MotionEvent obtain(long down, long at, int action, float x, float y, int meta) { return null; }
    public void setSource(int source) {}
    public void recycle() {}
}
