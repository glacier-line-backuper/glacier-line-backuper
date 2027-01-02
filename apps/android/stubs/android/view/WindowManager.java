package android.view;
public interface WindowManager {
    class LayoutParams extends ViewGroup.LayoutParams {
        public int x;
        public int y;
        public int gravity;
        public int flags;
        public int type;
        public LayoutParams(int w, int h, int type, int flags, int format) { super(w, h); }
    }
    void addView(View view, ViewGroup.LayoutParams params);
    void updateViewLayout(View view, ViewGroup.LayoutParams params);
    void removeViewImmediate(View view);
}
