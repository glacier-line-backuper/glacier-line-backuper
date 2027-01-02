package android.content;
public class Intent {
    public Intent(String action) {}
    public Intent(Context context, Class<?> cls) {}
    public Intent addCategory(String category) { throw new RuntimeException("outline"); }
    public Intent setType(String type) { throw new RuntimeException("outline"); }
    public Intent putExtra(String name, String value) { throw new RuntimeException("outline"); }
    public String getStringExtra(String name) { throw new RuntimeException("outline"); }
    public android.net.Uri getData() { throw new RuntimeException("outline"); }
    public Intent setFlags(int flags) { throw new RuntimeException("outline"); }
    public Intent setData(android.net.Uri data) { throw new RuntimeException("outline"); }

    public Intent addFlags(int flags) {
        throw new RuntimeException("stub");
    }
}
