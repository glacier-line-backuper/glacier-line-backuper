package android.view;
public abstract class Window {
    public abstract View getDecorView();
    public abstract void setStatusBarColor(int color);
    public abstract void setNavigationBarColor(int color);
    public void setBackgroundDrawable(android.graphics.drawable.Drawable drawable) { throw new RuntimeException("outline"); }
}
