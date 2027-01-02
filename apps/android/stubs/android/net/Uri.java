package android.net;
public abstract class Uri {
    public static Uri parse(String uriString) { throw new RuntimeException("outline"); }
    public abstract String getScheme();
    public abstract String getHost();
    public abstract int getPort();
    public abstract String getPath();
}
