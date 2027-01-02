package android.view;
public class View {
    public interface OnClickListener {
        void onClick(View v);
    }
    public View(android.content.Context context) {}
    public void setId(int id) { throw new RuntimeException("outline"); }
    public void setPadding(int left, int top, int right, int bottom) { throw new RuntimeException("outline"); }
    public void setBackgroundColor(int color) { throw new RuntimeException("outline"); }
    public void setEnabled(boolean enabled) { throw new RuntimeException("outline"); }
    public void setOnClickListener(OnClickListener l) { throw new RuntimeException("outline"); }
    public void setLayoutParams(ViewGroup.LayoutParams params) { throw new RuntimeException("outline"); }
    public void setBackground(android.graphics.drawable.Drawable background) { throw new RuntimeException("outline"); }
    public void setVisibility(int visibility) { throw new RuntimeException("outline"); }
    public void setAlpha(float alpha) { throw new RuntimeException("outline"); }
    public void setClickable(boolean clickable) { throw new RuntimeException("outline"); }
    public void setMinimumHeight(int minHeight) { throw new RuntimeException("outline"); }
    public void setSystemUiVisibility(int visibility) { throw new RuntimeException("outline"); }
    public void setContentDescription(CharSequence words) { throw new RuntimeException("outline"); }
    public void setElevation(float elevation) { throw new RuntimeException("outline"); }
    public void setStateListAnimator(android.animation.StateListAnimator animator) { throw new RuntimeException("outline"); }
    public void setImportantForAccessibility(int mode) { throw new RuntimeException("outline"); }
    public final int getHeight() { throw new RuntimeException("outline"); }
}
