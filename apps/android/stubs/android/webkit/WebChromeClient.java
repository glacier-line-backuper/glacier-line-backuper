package android.webkit;
public class WebChromeClient {
    public abstract static class FileChooserParams {
        public static android.net.Uri[] parseResult(int resultCode, android.content.Intent data) { throw new RuntimeException("outline"); }
        public abstract android.content.Intent createIntent();
    }
    public boolean onShowFileChooser(WebView view, ValueCallback<android.net.Uri[]> callback, FileChooserParams params) { throw new RuntimeException("outline"); }
}
