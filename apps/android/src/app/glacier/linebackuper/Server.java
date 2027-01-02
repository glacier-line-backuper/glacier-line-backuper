package app.glacier.linebackuper;

import android.content.Context;
import java.io.BufferedReader;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.Map;
import java.util.TimeZone;

/**
 * The app's own server: the program that keeps the backup on a computer, started here as a
 * process of this app. It listens on this phone's own address only, on a port Android gives it,
 * and answers nobody without the word this app made for it at its start. Other apps can reach the
 * port, but not that word: it is handed over in the environment, which only this app can see.
 */
final class Server {
    private static final String TOLD = "GLB_LISTENING ";

    private static Server running;

    private final Process process;
    private final OutputStream input;
    final String address;
    final String token;

    private Server(Process process, String address, String token) {
        this.process = process;
        this.input = process.getOutputStream();
        this.address = address;
        this.token = token;
    }

    /** Where the backup is: in the app's own folder, which no other app can open. */
    static File backup(Context context) {
        return new File(context.getFilesDir(), "backup");
    }

    /** Where the reader leaves the chats for the server. */
    static File inbox(Context context) {
        return new File(context.getFilesDir(), "inbox");
    }

    /** The server, started if it does not run. Takes a moment: not for the thread of the screen. */
    static synchronized Server of(Context context) throws IOException {
        if (running != null && running.process.isAlive()) {
            return running;
        }
        running = start(context);
        return running;
    }

    private static Server start(Context context) throws IOException {
        File files = context.getFilesDir();
        backup(context).mkdirs();
        inbox(context).mkdirs();
        new File(files, "index").mkdirs();
        byte[] word = new byte[32];
        new SecureRandom().nextBytes(word);
        StringBuilder token = new StringBuilder();
        for (byte one : word) {
            token.append(String.format(java.util.Locale.ROOT, "%02x", one & 0xff));
        }
        ProcessBuilder builder = new ProcessBuilder(
                new File(context.getApplicationInfo().nativeLibraryDir, "libglbserver.so").getPath());
        builder.directory(files);
        builder.redirectErrorStream(true);
        Map<String, String> all = builder.environment();
        all.put("GLB_BIND", "127.0.0.1:0");
        all.put("GLB_BACKUP_DIR", backup(context).getPath());
        all.put("GLB_INDEX_PATH", new File(files, "index/index.db").getPath());
        all.put("GLB_COLLECTOR_DIR", new File(files, "collector").getPath());
        all.put("GLB_PHONE_INBOX", inbox(context).getPath());
        all.put("GLB_SESSION_TOKEN", token.toString());
        all.put("TMPDIR", context.getCacheDir().getPath());
        all.put("HOME", files.getPath());
        all.put("TZ", zone());
        final Process process = builder.start();
        final BufferedReader said = new BufferedReader(new InputStreamReader(process.getInputStream(), StandardCharsets.UTF_8));
        StringBuilder last = new StringBuilder();
        for (String line = said.readLine(); line != null; line = said.readLine()) {
            if (line.startsWith(TOLD)) {
                // What it says from now on is read and dropped: with nobody reading it would stand still.
                Thread rest = new Thread(new Runnable() {
                    @Override
                    public void run() {
                        try {
                            while (said.readLine() != null) {
                                continue;
                            }
                        } catch (IOException ended) {
                            // It has ended.
                        }
                    }
                }, "server-output");
                rest.setDaemon(true);
                rest.start();
                return new Server(process, "http://" + line.substring(TOLD.length()).trim(), token.toString());
            }
            last.append(line).append('\n');
            if (last.length() > 2000) {
                last.delete(0, last.length() - 2000);
            }
        }
        int code = -1;
        try {
            code = process.waitFor();
        } catch (InterruptedException none) {
            Thread.currentThread().interrupt();
        }
        throw new IOException("the server ended (" + code + "): " + last.toString().trim());
    }

    /** The clock of the phone in the words every system knows, as it has no list of places. */
    private static String zone() {
        int minutes = offset();
        String clock = String.format(java.util.Locale.ROOT, "%02d:%02d", Math.abs(minutes) / 60, Math.abs(minutes) % 60);
        // (There the sign says how far world time is ahead.)
        return "<" + (minutes < 0 ? "-" : "+") + clock.replace(":", "") + ">" + (minutes < 0 ? "" : "-") + clock;
    }

    /** How many minutes the clock of the phone is ahead of world time. */
    static int offset() {
        return TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 60000;
    }

    /** What the server makes of a chat left in its folder. */
    Map<?, ?> take(String file) throws IOException {
        HttpURLConnection asked = (HttpURLConnection) new URL(address + "/api/phone/take").openConnection();
        try {
            asked.setRequestMethod("POST");
            asked.setRequestProperty("X-GLB-Token", token);
            asked.setRequestProperty("Content-Type", "application/json");
            asked.setConnectTimeout(5000);
            asked.setReadTimeout(300000);
            asked.setDoOutput(true);
            OutputStream out = asked.getOutputStream();
            out.write(("{\"file\": " + Json.quoted(file) + ", \"utc_offset\": " + offset() + "}").getBytes(StandardCharsets.UTF_8));
            out.close();
            int code = asked.getResponseCode();
            InputStream from = code / 100 == 2 ? asked.getInputStream() : asked.getErrorStream();
            String text = from == null ? "" : new String(Copy.all(from), StandardCharsets.UTF_8);
            if (code / 100 != 2) {
                throw new IOException(code + " " + text);
            }
            return (Map<?, ?>) Json.of(text);
        } finally {
            asked.disconnect();
        }
    }

    /** The name and the kind of something the server gives for saving. */
    String[] about(String url) throws IOException {
        HttpURLConnection asked = (HttpURLConnection) new URL(url).openConnection();
        asked.setRequestProperty("X-GLB-Token", token);
        asked.getInputStream().close();
        String type = asked.getContentType();
        String told = asked.getHeaderField("Content-Disposition");
        int at = told == null ? -1 : told.indexOf("''");
        String path = new URL(url).getPath();
        String name = at >= 0 ? told.substring(at + 2) : path.substring(path.lastIndexOf('/') + 1);
        return new String[] {java.net.URLDecoder.decode(name.replace("+", "%2B"), "UTF-8"), type == null ? "application/octet-stream" : type};
    }

    /** Something the server gives for saving, with the word it asks for. */
    InputStream open(String url) throws IOException {
        HttpURLConnection asked = (HttpURLConnection) new URL(url).openConnection();
        asked.setRequestProperty("X-GLB-Token", token);
        return asked.getInputStream();
    }
}
