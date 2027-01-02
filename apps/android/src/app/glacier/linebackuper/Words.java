package app.glacier.linebackuper;

import java.util.Locale;

/** The app's words in Chinese or English: as the device is set. */
final class Words {
    private Words() {}

    static boolean chinese() {
        return "zh".equals(Locale.getDefault().getLanguage());
    }

    static String of(String chinese, String english) {
        return chinese() ? chinese : english;
    }
}
