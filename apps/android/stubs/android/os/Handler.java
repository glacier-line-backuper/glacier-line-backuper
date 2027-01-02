package android.os;
public class Handler {
    public Handler(Looper looper) {}
    public final boolean post(Runnable r) { throw new RuntimeException("outline"); }
    public final boolean postDelayed(Runnable r, long delayMillis) { throw new RuntimeException("outline"); }
    public final void removeCallbacks(Runnable r) { throw new RuntimeException("outline"); }
}
