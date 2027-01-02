package android.webkit;
public class WebViewClient {
    public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) { throw new RuntimeException("outline"); }
    public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) { throw new RuntimeException("outline"); }
}
