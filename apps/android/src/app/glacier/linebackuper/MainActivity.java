package app.glacier.linebackuper;

import android.app.Activity;
import android.content.ContentValues;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.MediaStore;
import android.webkit.DownloadListener;
import android.webkit.JavascriptInterface;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.LinearLayout;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.time.LocalDate;
import java.util.Locale;

/**
 * The app's one screen: the same pages as on a computer, shown from the files the app brings
 * along, with the backup coming from the app's own server.
 */
public final class MainActivity extends Activity {
    private static final String LINE = "jp.naver.line.android";
    /**
     * Where the pages are, as far as they know. The address of the server is another one at every
     * start, and what the pages keep (the language, what was read already) is kept by address.
     * Nothing is ever asked of this one: the app answers for it itself.
     */
    private static final String PAGES = "http://phone.localhost";
    private static final int SAVE = 1;
    private static final int EXPORT = 2;
    private static final int CHOOSE = 3;

    private WebView pages;
    private volatile Server server;
    /** What is saved once the user has said where. */
    private String wanted;
    private ValueCallback<Uri[]> choosing;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        // Android writes its own signs on it in white, and the pages begin with a bar of this colour.
        getWindow().setStatusBarColor(0xff0f172a);
        say(Words.of("正在打開備份…", "Opening the backup…"));
    }

    private void say(String words) {
        Look look = new Look(this);
        LinearLayout all = look.column();
        all.setGravity(Look.MIDDLE);
        all.setPadding(look.dp(32), look.dp(32), look.dp(32), look.dp(32));
        all.setBackgroundColor(look.ground);
        all.addView(look.logo(72));
        android.widget.TextView text = look.text(words, 16, look.ink, false);
        text.setGravity(Look.MIDDLE);
        all.addView(text, look.under(16));
        setContentView(all);
    }

    /** Have the server run, and show its pages if they are not. */
    private void connect() {
        new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    final Server now = Server.of(MainActivity.this);
                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            if (server != now) {
                                server = now;
                                show();
                            }
                        }
                    });
                } catch (final IOException none) {
                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            say(Words.of("無法打開備份：\n", "The backup could not be opened:\n") + none.getMessage());
                        }
                    });
                }
            }
        }, "connect").start();
    }

    private void show() {
        if (pages != null) {
            pages.destroy();
        }
        pages = new WebView(this);
        WebSettings settings = pages.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        // Two fingers make a picture larger.
        settings.setBuiltInZoomControls(true);
        settings.setDisplayZoomControls(false);
        pages.setWebViewClient(new Pages());
        pages.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> callback, FileChooserParams asked) {
                if (choosing != null) {
                    choosing.onReceiveValue(null);
                }
                choosing = callback;
                try {
                    startActivityForResult(asked.createIntent(), CHOOSE);
                    return true;
                } catch (RuntimeException none) {
                    choosing = null;
                    return false;
                }
            }
        });
        pages.setDownloadListener(new DownloadListener() {
            @Override
            public void onDownloadStart(String url, String agent, String disposition, String type, long length) {
                if (ofServer(url)) {
                    save(url);
                }
            }
        });
        pages.addJavascriptInterface(new Bridge(), "GlbPhone");
        setContentView(pages);
        pages.loadUrl(PAGES + "/");
    }

    private boolean ofServer(String url) {
        Server now = server;
        return now != null && url.startsWith(now.address + "/");
    }

    /** Have the user say where a file of the backup goes: the server says what it is called. */
    private void save(final String url) {
        new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    final String[] about = server.about(url);
                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            wanted = url;
                            ask(SAVE, about[1], about[0]);
                        }
                    });
                } catch (IOException none) {
                    State.note("failed", Words.of("沒有存成：", "It was not saved: ") + none.getMessage());
                }
            }
        }, "ask").start();
    }

    /** The pages come out of the app itself, the backup from the server. */
    private final class Pages extends WebViewClient {
        @Override
        public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            Uri url = request.getUrl();
            if (ofServer(url.toString())) {
                // Nothing of the backup is shown as a page of its own: a saved web page would
                // be one of this app then.
                save(url.toString());
                return true;
            }
            if (url.toString().equals(PAGES + "/")) {
                return false;
            }
            String scheme = url.getScheme();
            if ("http".equals(scheme) || "https".equals(scheme) || "mailto".equals(scheme)) {
                try {
                    startActivity(new Intent("android.intent.action.VIEW").setData(url));
                } catch (RuntimeException none) {
                    // Nothing on this phone opens it.
                }
            }
            return true;
        }

        @Override
        public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
            String url = request.getUrl().toString();
            if (!url.startsWith(PAGES + "/")) {
                return null;
            }
            String path = request.getUrl().getPath();
            String name = path == null || path.equals("/") ? "index.html" : path.substring(1);
            try {
                InputStream file = getAssets().open("web/" + name);
                if (name.equals("index.html")) {
                    Server now = server;
                    String page = new String(Copy.all(file), StandardCharsets.UTF_8);
                    String told = "<head><script>window.__GLB_BOOTSTRAP__ = {\"apiBaseUrl\": " + Json.quoted(now.address)
                            + ", \"token\": " + Json.quoted(now.token) + "};</script>";
                    file = new ByteArrayInputStream(page.replace("<head>", told).getBytes(StandardCharsets.UTF_8));
                }
                return new WebResourceResponse(type(name), "utf-8", file);
            } catch (IOException none) {
                // Never `null`: that would send the question to whoever listens there.
                return new WebResourceResponse("text/plain", "utf-8", new ByteArrayInputStream(new byte[0]));
            }
        }
    }

    private static String type(String name) {
        String end = name.substring(name.lastIndexOf('.') + 1).toLowerCase(Locale.ROOT);
        return end.equals("html") ? "text/html" : end.equals("js") ? "text/javascript" : end.equals("css") ? "text/css"
                : end.equals("png") ? "image/png" : end.equals("svg") ? "image/svg+xml" : end.equals("woff2") ? "font/woff2"
                : end.equals("json") || end.equals("webmanifest") ? "application/json" : "application/octet-stream";
    }

    /** What the pages may ask of the app: `web/src/lib/phone.ts` says what each does. */
    private final class Bridge {
        @JavascriptInterface
        public void start() {
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    ReadService service = ReadService.running;
                    if (service == null) {
                        // (Which is told as not allowed.)
                        State.phase("idle");
                        return;
                    }
                    Intent line = getPackageManager().getLaunchIntentForPackage(LINE);
                    if (line == null) {
                        State.note("failed", Words.of("這支手機沒有安裝 LINE。", "LINE is not installed on this phone."));
                        return;
                    }
                    service.start();
                    startActivity(line);
                }
            });
        }

        @JavascriptInterface
        public void stop() {
            ReadService service = ReadService.running;
            if (service != null) {
                service.stop();
            }
        }

        @JavascriptInterface
        public String state() {
            return State.json(ReadService.running != null);
        }

        @JavascriptInterface
        public void openSettings() {
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    startActivity(new Intent("android.settings.ACCESSIBILITY_SETTINGS"));
                }
            });
        }

        @JavascriptInterface
        public void exportBackup() {
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    ReadService service = ReadService.running;
                    if (service == null || !service.busy()) {
                        ask(EXPORT, "application/zip", "glacier-line-backup-" + LocalDate.now() + ".zip");
                    }
                }
            });
        }

        @JavascriptInterface
        public String saveText(String name, String type, String text) {
            if (Build.VERSION.SDK_INT < 29) {
                return "";
            }
            String plain = name.replaceAll("[\\\\/:*?\"<>|\\p{Cntrl}]", "_");
            try {
                ContentValues values = new ContentValues();
                values.put("_display_name", plain);
                values.put("mime_type", type);
                Uri made = getContentResolver().insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
                OutputStream out = getContentResolver().openOutputStream(made);
                try {
                    out.write(text.getBytes(StandardCharsets.UTF_8));
                } finally {
                    out.close();
                }
                return "Download/" + plain;
            } catch (IOException | RuntimeException none) {
                return "";
            }
        }
    }

    private void ask(int what, String type, String name) {
        try {
            startActivityForResult(new Intent("android.intent.action.CREATE_DOCUMENT")
                    .addCategory("android.intent.category.OPENABLE").setType(type)
                    .putExtra("android.intent.extra.TITLE", name), what);
        } catch (RuntimeException none) {
            State.note("failed", Words.of("這支手機沒有選擇檔案的畫面。", "This phone has no screen for choosing a file."));
        }
    }

    @Override
    protected void onActivityResult(final int what, int result, Intent data) {
        if (what == CHOOSE) {
            if (choosing != null) {
                choosing.onReceiveValue(WebChromeClient.FileChooserParams.parseResult(result, data));
                choosing = null;
            }
            return;
        }
        final Uri to = data == null ? null : data.getData();
        if (to == null) {
            return;
        }
        final String from = wanted;
        if (what == EXPORT) {
            State.note("exporting", "");
        }
        new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    OutputStream out = getContentResolver().openOutputStream(to);
                    int files = 0;
                    try {
                        if (what == EXPORT) {
                            files = Copy.folder(Server.backup(MainActivity.this), out);
                        } else {
                            InputStream in = server.open(from);
                            try {
                                Copy.stream(in, out);
                            } finally {
                                in.close();
                            }
                        }
                    } finally {
                        out.close();
                    }
                    if (what == EXPORT) {
                        State.note("exported", Words.of("已寫出 " + files + " 個檔案。", files + " files were written."));
                    }
                } catch (Exception none) {
                    State.note("failed", Words.of("沒有存成：", "It was not saved: ") + none.getMessage());
                }
            }
        }, "save").start();
    }

    @Override
    protected void onResume() {
        super.onResume();
        ReadService service = ReadService.running;
        if (service != null) {
            service.closeEnd();
        }
        // Android may have ended the server while the app was away.
        connect();
    }

    @Override
    public void onBackPressed() {
        if (pages != null && pages.canGoBack()) {
            pages.goBack();
        } else {
            super.onBackPressed();
        }
    }

    @Override
    protected void onDestroy() {
        if (pages != null) {
            pages.destroy();
        }
        super.onDestroy();
    }
}
