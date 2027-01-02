package app.glacier.linebackuper;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.Arrays;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

/** Files and folders, written somewhere else. */
final class Copy {
    private Copy() {}

    static long stream(InputStream from, OutputStream to) throws IOException {
        byte[] some = new byte[65536];
        long all = 0;
        for (int read = from.read(some); read >= 0; read = from.read(some)) {
            to.write(some, 0, read);
            all += read;
        }
        return all;
    }

    static byte[] all(InputStream from) throws IOException {
        ByteArrayOutputStream all = new ByteArrayOutputStream();
        try {
            stream(from, all);
        } finally {
            from.close();
        }
        return all.toByteArray();
    }

    /** All of a folder as one zip; tells how many files went into it. */
    static int folder(File folder, OutputStream to) throws IOException {
        ZipOutputStream zip = new ZipOutputStream(to);
        int count = put(folder, "", zip);
        zip.finish();
        return count;
    }

    private static int put(File folder, String under, ZipOutputStream zip) throws IOException {
        File[] all = folder.listFiles();
        if (all == null) {
            throw new IOException("cannot be read: " + under);
        }
        Arrays.sort(all);
        int count = 0;
        for (File one : all) {
            String name = under + one.getName();
            if (one.isDirectory()) {
                count += put(one, name + "/", zip);
                continue;
            }
            zip.putNextEntry(new ZipEntry(name));
            FileInputStream from = new FileInputStream(one);
            try {
                stream(from, zip);
            } finally {
                from.close();
            }
            zip.closeEntry();
            count += 1;
        }
        return count;
    }

    /** Empties a folder of the app's own. */
    static void clear(File folder) {
        File[] all = folder.listFiles();
        for (File one : all == null ? new File[0] : all) {
            if (one.isFile()) {
                one.delete();
            }
        }
    }
}
