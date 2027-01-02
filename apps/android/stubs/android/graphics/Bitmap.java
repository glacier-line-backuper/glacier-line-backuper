package android.graphics;
public final class Bitmap {
    public enum Config { ARGB_8888 }
    public enum CompressFormat { JPEG, PNG }
    public static Bitmap wrapHardwareBuffer(android.hardware.HardwareBuffer buffer, ColorSpace space) { throw new RuntimeException("outline"); }
    public static Bitmap createBitmap(Bitmap source, int x, int y, int width, int height) { throw new RuntimeException("outline"); }
    public Bitmap copy(Config config, boolean mutable) { throw new RuntimeException("outline"); }
    public boolean compress(CompressFormat format, int quality, java.io.OutputStream stream) { throw new RuntimeException("outline"); }
    public int getPixel(int x, int y) { throw new RuntimeException("outline"); }
    public int getWidth() { throw new RuntimeException("outline"); }
    public int getHeight() { throw new RuntimeException("outline"); }
    public void recycle() { throw new RuntimeException("outline"); }
}
