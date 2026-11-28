package app.valet;

import android.app.Activity;
import android.content.Intent;
import android.content.res.ColorStateList;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.ImageDecoder;
import android.graphics.Matrix;
import android.graphics.SurfaceTexture;
import android.graphics.Typeface;
import android.graphics.drawable.AnimatedImageDrawable;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.media.MediaPlayer;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.TextUtils;
import android.util.Log;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.Surface;
import android.view.TextureView;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.PopupMenu;
import android.widget.TextView;

import java.io.File;
import java.time.Instant;
import java.time.LocalDate;
import java.time.ZoneId;
import java.util.Date;

/**
 * An alarm, full screen (over the lock screen): what it's for, a live
 * countdown to its start (counting up once started), Snooze or Stop. It
 * looks as set in valet (see {@link Look}): a background picture, GIF or
 * video filling the screen, the buttons' colours; Snooze's ▾ lists other
 * lengths.
 */
public class RingActivity extends Activity {
    private static final int ACCENT = 0xFF60A5FA;    // blue-400
    private static final int LATE = 0xFFFBBF24;      // amber-400, once started
    private static final int MUTED = 0xFFA8A29E;     // stone-400
    private static final int SHADOW = 0x99000000;

    private final Handler tick = new Handler(Looper.getMainLooper());
    private MediaPlayer player;
    /** The background shown, and its size (0 until known). */
    private View backdrop;
    private int mediaW, mediaH;
    private Look look;
    private long start;
    private TextView label, count, caption;

    private final Runnable update = new Runnable() {
        @Override
        public void run() {
            long now = System.currentTimeMillis();
            long left = start - now;
            count.setText(countdown(left));
            boolean late = left <= 0;
            caption.setText(late ? "since it started" : "until it starts");
            count.setTextColor(late ? LATE : Color.WHITE);
            label.setTextColor(late ? LATE : ACCENT);
            // Next tick on the second the countdown changes.
            long next = Math.floorMod(left, 1000L);
            tick.postDelayed(this, (next == 0 ? 1000 : next) + 5);
        }
    };

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (Build.VERSION.SDK_INT < 27) {
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED | WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON);
        }
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        show(getIntent());
    }

    /** Another alarm while this one shows (one screen for all): show the newer. */
    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        tick.removeCallbacks(update);
        show(intent);
        if (start > 0) update.run();
    }

    private void show(Intent intent) {
        int id = intent.getIntExtra("id", 0);
        Bundle about = AlarmReceiver.about(intent);
        long at = intent.getLongExtra("at", System.currentTimeMillis());
        String day = about.getString("day");
        start = day == null ? about.getLong("start") : 0;
        LocalDate today = LocalDate.now();
        release();
        look = Look.of(this);
        boolean art = look.media != null;

        FrameLayout root = new FrameLayout(this);
        if (art) background(root);

        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(28), dp(56), dp(28), dp(32));
        // Drawn under the system bars (always from Android 15; with a background, before too).
        box.setOnApplyWindowInsetsListener((v, insets) -> {
            v.setPadding(dp(28) + insets.getSystemWindowInsetLeft(), dp(56) + insets.getSystemWindowInsetTop(),
                dp(28) + insets.getSystemWindowInsetRight(), dp(32) + insets.getSystemWindowInsetBottom());
            return insets;
        });

        // "Today · 14:30", what it is, then the countdown: "12:04", "until it starts".
        LinearLayout middle = new LinearLayout(this);
        middle.setOrientation(LinearLayout.VERTICAL);
        middle.setGravity(Gravity.CENTER);
        label = text("", 15, ACCENT, Typeface.create("sans-serif-medium", Typeface.NORMAL));
        label.setLetterSpacing(0.12f);
        label.setAllCaps(true);
        TextView title = text(AlarmReceiver.title(about), 30, Color.WHITE, Typeface.create("sans-serif", Typeface.NORMAL));
        title.setMaxLines(3);
        title.setEllipsize(TextUtils.TruncateAt.END);
        title.setPadding(0, dp(12), 0, dp(40));
        count = text("", 84, Color.WHITE, Typeface.create("sans-serif-light", Typeface.NORMAL));
        count.setFontFeatureSettings("tnum");
        count.setSingleLine(true);
        caption = text("", 17, MUTED, Typeface.create("sans-serif", Typeface.NORMAL));
        for (TextView t : new TextView[] {label, title, count, caption}) {
            if (art) t.setShadowLayer(dp(6), 0, dp(1), SHADOW);
            middle.addView(t);
        }

        if (day != null) {
            label.setText(AlarmReceiver.day(LocalDate.parse(day), today));
            count.setText("All day");
            count.setTextSize(TypedValue.COMPLEX_UNIT_SP, 56);
            caption.setVisibility(View.GONE);
        } else if (start == 0) {
            // Not tied to an event: the alarm's own time.
            label.setText("Alarm");
            count.setText(AlarmReceiver.clock(this, about, at));
            caption.setVisibility(View.GONE);
        } else {
            LocalDate d = Instant.ofEpochMilli(start).atZone(ZoneId.systemDefault()).toLocalDate();
            label.setText(AlarmReceiver.day(d, today) + "  ·  " + android.text.format.DateFormat.getTimeFormat(this).format(new Date(start)));
        }
        box.addView(middle, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1));

        LinearLayout buttons = new LinearLayout(this);
        buttons.setOrientation(LinearLayout.HORIZONTAL);
        View snooze = snoozeButton(id, about, at);
        Button stop = button("Stop", look.stop, Look.ink(look.stop));
        stop.setOnClickListener(v -> send(AlarmReceiver.STOP, id, about, at));
        LinearLayout.LayoutParams left = new LinearLayout.LayoutParams(0, dp(64), 1.25f);
        left.rightMargin = dp(6);
        LinearLayout.LayoutParams right = new LinearLayout.LayoutParams(0, dp(64), 1);
        right.leftMargin = dp(6);
        buttons.addView(snooze, left);
        buttons.addView(stop, right);
        box.addView(buttons);
        root.addView(box, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        setContentView(root);
    }

    /**
     * Snooze, for the length set in valet, and its ▾: a list of the others
     * (1 minute to 1 hour). One pill, split by a thin line.
     */
    private View snoozeButton(int id, Bundle about, long at) {
        int ink = look.snoozeInk();
        LinearLayout pill = new LinearLayout(this);
        pill.setOrientation(LinearLayout.HORIZONTAL);
        pill.setGravity(Gravity.CENTER_VERTICAL);
        GradientDrawable fill = new GradientDrawable();
        fill.setColor(look.snoozeFill());
        fill.setCornerRadius(dp(32));
        pill.setBackground(fill);
        pill.setClipToOutline(true);

        Button main = button("Snooze " + Look.minutes(look.snoozeMinutes), Color.TRANSPARENT, ink);
        // Smaller rather than cut, on a narrow phone.
        main.setPadding(dp(8), 0, dp(4), 0);
        main.setAutoSizeTextTypeUniformWithConfiguration(12, 18, 1, TypedValue.COMPLEX_UNIT_SP);
        main.setOnClickListener(v -> snooze(id, about, at, look.snoozeMinutes));
        View line = new View(this);
        line.setBackgroundColor((ink & 0x00FFFFFF) | 0x4D000000);
        TextView arrow = text("▾", 22, ink, Typeface.DEFAULT);
        arrow.setContentDescription("Snooze for…");
        arrow.setBackground(new RippleDrawable(pressed(ink == Color.WHITE ? 0x33FFFFFF : 0x221C1917), null, new ColorDrawable(Color.WHITE)));
        arrow.setOnClickListener(v -> {
            PopupMenu menu = new PopupMenu(this, arrow, Gravity.END);
            for (int i = 0; i < Look.SNOOZES.length; i++) {
                int m = Look.SNOOZES[i];
                menu.getMenu().add(0, m, i, m == 60 ? "1 hour" : m == 1 ? "1 minute" : m + " minutes");
            }
            menu.setOnMenuItemClickListener(item -> {
                snooze(id, about, at, item.getItemId());
                return true;
            });
            menu.show();
        });
        pill.addView(main, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
        pill.addView(line, new LinearLayout.LayoutParams(dp(1), dp(28)));
        pill.addView(arrow, new LinearLayout.LayoutParams(dp(48), ViewGroup.LayoutParams.MATCH_PARENT));
        return pill;
    }

    private void snooze(int id, Bundle about, long at, int minutes) {
        sendBroadcast(new Intent(this, AlarmReceiver.class).setAction(AlarmReceiver.SNOOZE)
            .putExtras(about).putExtra("id", id).putExtra("at", at).putExtra("minutes", minutes));
        finish();
    }

    /**
     * The background, under everything, filling the screen as framed in
     * valet, darkened as set; the system bars drawn over it.
     */
    private void background(FrameLayout root) {
        Window w = getWindow();
        w.setStatusBarColor(Color.TRANSPARENT);
        w.setNavigationBarColor(Color.TRANSPARENT);
        if (Build.VERSION.SDK_INT >= 30) {
            w.setDecorFitsSystemWindows(false);
        } else {
            root.setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
        FrameLayout.LayoutParams all = new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
        if (look.video()) {
            TextureView video = new TextureView(this);
            video.setSurfaceTextureListener(new TextureView.SurfaceTextureListener() {
                @Override
                public void onSurfaceTextureAvailable(SurfaceTexture st, int width, int height) {
                    play(video, st);
                }

                @Override
                public void onSurfaceTextureSizeChanged(SurfaceTexture st, int width, int height) {
                    frame();
                }

                @Override
                public boolean onSurfaceTextureDestroyed(SurfaceTexture st) {
                    release();
                    return true;
                }

                @Override
                public void onSurfaceTextureUpdated(SurfaceTexture st) {
                }
            });
            backdrop = video;
        } else {
            ImageView image = new ImageView(this);
            image.setScaleType(ImageView.ScaleType.MATRIX);
            backdrop = image;
            File file = look.media;
            int screen = Math.max(getResources().getDisplayMetrics().widthPixels, getResources().getDisplayMetrics().heightPixels);
            new Thread(() -> {
                Drawable d = decode(file, screen);
                runOnUiThread(() -> {
                    if (backdrop != image || d == null) return;
                    mediaW = d.getIntrinsicWidth();
                    mediaH = d.getIntrinsicHeight();
                    image.setImageDrawable(d);
                    if (Build.VERSION.SDK_INT >= 28 && d instanceof AnimatedImageDrawable) {
                        ((AnimatedImageDrawable) d).setRepeatCount(AnimatedImageDrawable.REPEAT_INFINITE);
                        ((AnimatedImageDrawable) d).start();
                    }
                    frame();
                });
            }).start();
        }
        backdrop.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> frame());
        root.addView(backdrop, all);
        View dim = new View(this);
        dim.setBackgroundColor(Color.argb(look.dim * 255 / 100, 0, 0, 0));
        root.addView(dim, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
    }

    /** A picture or a GIF (animated from Android 9), no bigger than needed to fill a `screen`-pixel screen. */
    private static Drawable decode(File file, int screen) {
        try {
            if (Build.VERSION.SDK_INT >= 28) {
                return ImageDecoder.decodeDrawable(ImageDecoder.createSource(file), (decoder, info, source) -> {
                    int small = Math.min(info.getSize().getWidth(), info.getSize().getHeight());
                    int sample = 1;
                    while (small / (sample * 2) >= screen) sample *= 2;
                    decoder.setTargetSampleSize(sample);
                });
            }
            BitmapFactory.Options o = new BitmapFactory.Options();
            o.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(file.getPath(), o);
            int small = Math.min(o.outWidth, o.outHeight);
            o.inJustDecodeBounds = false;
            o.inSampleSize = 1;
            while (small / (o.inSampleSize * 2) >= screen) o.inSampleSize *= 2;
            Bitmap b = BitmapFactory.decodeFile(file.getPath(), o);
            return b == null ? null : new BitmapDrawable(null, b);
        } catch (Exception | OutOfMemoryError e) {
            Log.w("valet", "alarm background not shown: " + e);
            return null;
        }
    }

    /** The video, looping, without sound (the alarm rings already). */
    private void play(TextureView view, SurfaceTexture st) {
        release();
        MediaPlayer mp = new MediaPlayer();
        player = mp;
        try {
            mp.setDataSource(look.media.getPath());
            mp.setSurface(new Surface(st));
            mp.setLooping(true);
            mp.setVolume(0, 0);
            mp.setOnVideoSizeChangedListener((p, width, height) -> {
                mediaW = width;
                mediaH = height;
                frame();
            });
            mp.setOnPreparedListener(p -> {
                if (player != p) return;
                mediaW = p.getVideoWidth();
                mediaH = p.getVideoHeight();
                frame();
                p.start();
            });
            mp.setOnErrorListener((p, what, extra) -> {
                Log.w("valet", "alarm video not played: " + what + "/" + extra);
                view.setVisibility(View.GONE);
                return true;
            });
            mp.prepareAsync();
        } catch (Exception e) {
            Log.w("valet", "alarm video not played: " + e);
            view.setVisibility(View.GONE);
        }
    }

    /** The background framed on the screen as chosen (see {@link Look#crop}). */
    private void frame() {
        View v = backdrop;
        if (v == null || mediaW <= 0 || mediaH <= 0 || v.getWidth() == 0 || v.getHeight() == 0) return;
        float W = v.getWidth(), H = v.getHeight();
        Matrix m = Look.crop(mediaW, mediaH, W, H, look.x, look.y, look.zoom);
        if (v instanceof TextureView) {
            // A TextureView stretches the video to itself first.
            m.preScale(mediaW / W, mediaH / H);
            ((TextureView) v).setTransform(m);
            v.invalidate();
        } else if (v instanceof ImageView) {
            ((ImageView) v).setImageMatrix(m);
        }
    }

    private void release() {
        if (player != null) {
            try {
                player.release();
            } catch (Exception ignored) {
            }
            player = null;
        }
        backdrop = null;
        mediaW = mediaH = 0;
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (start > 0) update.run();
        if (player != null && mediaW > 0) player.start();
    }

    @Override
    protected void onPause() {
        super.onPause();
        tick.removeCallbacks(update);
        if (player != null && player.isPlaying()) player.pause();
    }

    @Override
    protected void onDestroy() {
        release();
        super.onDestroy();
    }

    /** Time to `left` ms from now, to the second: "4:07", "1:12:04", "2d 3:12:04"; time since, once past. */
    static String countdown(long left) {
        long s = left > 0 ? (left + 999) / 1000 : -left / 1000;
        long d = s / 86400, h = s / 3600 % 24, m = s / 60 % 60;
        s %= 60;
        if (d > 0) return String.format("%dd %d:%02d:%02d", d, h, m, s);
        if (h > 0) return String.format("%d:%02d:%02d", h, m, s);
        return String.format("%d:%02d", m, s);
    }

    private void send(String action, int id, Bundle about, long at) {
        try {
            AlarmReceiver.action(this, action, id, about, at).send();
        } catch (Exception ignored) {
        }
        finish();
    }

    private TextView text(String s, int sp, int color, Typeface face) {
        TextView t = new TextView(this);
        t.setText(s);
        t.setTextColor(color);
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        t.setTypeface(face);
        t.setGravity(Gravity.CENTER);
        return t;
    }

    private Button button(String s, int color, int ink) {
        Button b = new Button(this);
        b.setText(s);
        b.setAllCaps(false);
        b.setTextColor(ink);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 18);
        b.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        b.setStateListAnimator(null);
        b.setMaxLines(1);
        GradientDrawable pill = new GradientDrawable();
        pill.setColor(color);
        pill.setCornerRadius(dp(32));
        // Masked by the pill; a see-through one (inside Snooze's pill, which clips it) by its box.
        b.setBackground(new RippleDrawable(pressed(ink == Color.WHITE ? 0x33FFFFFF : 0x221C1917), pill, Color.alpha(color) == 0 ? new ColorDrawable(Color.WHITE) : null));
        return b;
    }

    /**
     * A ripple's colour when pressed only: a screen that comes up by itself
     * isn't in touch mode, and the first button, focused, would look lit.
     */
    private static ColorStateList pressed(int color) {
        return new ColorStateList(new int[][] {{android.R.attr.state_pressed}, {}}, new int[] {color, Color.TRANSPARENT});
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }
}
