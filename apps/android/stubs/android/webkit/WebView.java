package android.webkit;
public class WebView extends android.view.ViewGroup {
    public WebView(android.content.Context context) { super(context); }
    public WebSettings getSettings() { throw new RuntimeException("outline"); }
    public void setWebViewClient(WebViewClient client) { throw new RuntimeException("outline"); }
    public void setWebChromeClient(WebChromeClient client) { throw new RuntimeException("outline"); }
    public void setDownloadListener(DownloadListener listener) { throw new RuntimeException("outline"); }
    public void addJavascriptInterface(Object object, String name) { throw new RuntimeException("outline"); }
    public void loadUrl(String url) { throw new RuntimeException("outline"); }
    public boolean canGoBack() { throw new RuntimeException("outline"); }
    public void goBack() { throw new RuntimeException("outline"); }
    public void destroy() { throw new RuntimeException("outline"); }
}
