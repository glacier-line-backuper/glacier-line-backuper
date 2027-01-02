package app.glacier.linebackuper;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

/** The colours, light and dark, and the parts of what the app draws itself. */
final class Look {
    /** `@drawable/logo`, as `tools/mkapk.py` numbers it. */
    static final int LOGO = 0x7f030000;
    static final int MATCH = ViewGroup.LayoutParams.MATCH_PARENT;
    static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT;
    static final int LEFT = 3;
    static final int MIDDLE = 17;
    static final int UPRIGHT = 16;

    final Context context;
    final boolean dark;
    private final float density;
    /** Behind everything, on the cards, and on what stands on a card. */
    final int ground;
    final int card;
    final int well;
    final int ink;
    final int soft;
    final int line;
    final int main;
    final int onMain;
    final int good;

    Look(Context context) {
        this.context = context;
        dark = (context.getResources().getConfiguration().uiMode & 0x30) == 0x20;
        density = context.getResources().getDisplayMetrics().density;
        ground = dark ? 0xff0b1220 : 0xfff3f7fb;
        card = dark ? 0xff162033 : 0xffffffff;
        well = dark ? 0xff22304a : 0xffe5edf6;
        ink = dark ? 0xffe8eef7 : 0xff14202f;
        soft = dark ? 0xffa3b1c6 : 0xff566579;
        line = dark ? 0xff2b3a55 : 0xffd5dfea;
        main = dark ? 0xff6bb5f0 : 0xff1f6fb2;
        onMain = dark ? 0xff081522 : 0xffffffff;
        good = dark ? 0xff9cc7a6 : 0xff3f7350;
    }

    int dp(double size) {
        return (int) Math.round(size * density);
    }

    GradientDrawable shape(int colour, double corner, int edge) {
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(colour);
        shape.setCornerRadius(dp(corner));
        if (edge != 0) {
            shape.setStroke(Math.max(1, dp(1)), edge);
        }
        return shape;
    }

    /** The same, answering to a finger. */
    RippleDrawable pressed(int colour, double corner, int edge, int wave) {
        return new RippleDrawable(ColorStateList.valueOf(wave & 0xffffff | 0x33000000),
                shape(colour, corner, edge), shape(0xffffffff, corner, 0));
    }

    TextView text(String words, double size, int colour, boolean bold) {
        TextView view = new TextView(context);
        view.setText(words);
        view.setTextSize((float) size);
        view.setTextColor(colour);
        view.setLineSpacing(0, 1.15f);
        if (bold) {
            view.setTypeface(Typeface.DEFAULT_BOLD);
        }
        return view;
    }

    /** `first` for what is to be done next, else one of the quieter ones. */
    Button button(String words, boolean first, View.OnClickListener pressed) {
        Button button = new Button(context);
        button.setText(words);
        button.setAllCaps(false);
        button.setTextSize(first ? 17 : 16);
        button.setTypeface(Typeface.DEFAULT_BOLD);
        button.setTextColor(first ? onMain : main);
        button.setBackground(first ? pressed(main, 14, 0, onMain) : pressed(well, 14, 0, main));
        button.setPadding(dp(14), dp(11), dp(14), dp(11));
        button.setMinHeight(dp(52));
        button.setMinimumHeight(dp(52));
        button.setMinWidth(0);
        button.setStateListAnimator(null);
        button.setOnClickListener(pressed);
        return button;
    }

    ImageView logo(int size) {
        ImageView logo = new ImageView(context);
        logo.setImageResource(LOGO);
        logo.setImportantForAccessibility(2);
        logo.setLayoutParams(new LinearLayout.LayoutParams(dp(size), dp(size)));
        return logo;
    }

    LinearLayout column() {
        LinearLayout column = new LinearLayout(context);
        column.setOrientation(1);
        return column;
    }

    LinearLayout row() {
        LinearLayout row = new LinearLayout(context);
        row.setOrientation(0);
        row.setGravity(UPRIGHT);
        return row;
    }

    /** Room over `view`, which is as wide as what it is put into. */
    LinearLayout.LayoutParams under(double room) {
        LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(MATCH, WRAP);
        place.topMargin = dp(room);
        return place;
    }

    /** An equal part of a row. */
    LinearLayout.LayoutParams part(double room) {
        LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(0, WRAP, 1.0f);
        place.leftMargin = dp(room);
        return place;
    }
}
