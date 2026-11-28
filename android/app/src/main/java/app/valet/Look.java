package app.valet;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.Matrix;

import org.json.JSONObject;

import java.io.File;

/**
 * How the alarm screen looks, the same for every alarm (valet's Settings →
 * Alarm screen, kept by {@link Alarms}): the buttons' colours, Snooze's
 * length, and a background (a picture, a GIF or a video) framed as chosen.
 */
final class Look {
    /** What Snooze's list offers, in minutes (the same as valet's page). */
    static final int[] SNOOZES = {1, 2, 3, 5, 10, 20, 30, 45, 60};

    int stop = 0xFF2563EB;
    int snooze = Color.WHITE;
    /** Snooze see-through: its colour at an eighth. */
    boolean glass = true;
    /** Darkening over the background, 0 to 80 (%). */
    int dim = 30;
    int snoozeMinutes = 10;
    /** The background kept on the phone, or null; its type and framing. */
    File media;
    String type = "";
    double x = 0.5, y = 0.5, zoom = 1;

    static Look of(Context c) {
        Look l = new Look();
        SharedPreferences p = MainActivity.prefs(c);
        try {
            JSONObject o = new JSONObject(p.getString("look", "{}"));
            l.stop = color(o.optString("stop"), l.stop);
            l.snooze = color(o.optString("snooze"), l.snooze);
            l.glass = o.optBoolean("glass", l.glass);
            l.dim = Math.max(0, Math.min(80, o.optInt("dim", l.dim)));
            int m = o.optInt("snooze_minutes", l.snoozeMinutes);
            for (int s : SNOOZES) if (s == m) l.snoozeMinutes = m;
            JSONObject media = o.optJSONObject("media");
            File f = Alarms.background(c);
            // Only the background this look is for (a newer one may not have come yet).
            if (media != null && f.exists() && media.optLong("v") == p.getLong("look_media", -2)) {
                l.media = f;
                l.type = media.optString("type");
                l.x = clamp(media.optDouble("x", 0.5), 0, 1);
                l.y = clamp(media.optDouble("y", 0.5), 0, 1);
                l.zoom = clamp(media.optDouble("zoom", 1), 1, 4);
            }
        } catch (Exception ignored) {
        }
        return l;
    }

    boolean video() {
        return type.startsWith("video/");
    }

    /** Snooze's colour as drawn. */
    int snoozeFill() {
        return glass ? (snooze & 0x00FFFFFF) | 0x1F000000 : snooze;
    }

    /** Text on Snooze. */
    int snoozeInk() {
        return glass ? Color.WHITE : ink(snooze);
    }

    /** "10 min", "1 h". */
    static String minutes(int m) {
        return m == 60 ? "1 h" : m + " min";
    }

    /** White or near-black, whichever reads on `bg` (as valet's preview). */
    static int ink(int bg) {
        double l = 0.2126 * lin(Color.red(bg)) + 0.7152 * lin(Color.green(bg)) + 0.0722 * lin(Color.blue(bg));
        return l > 0.179 ? 0xFF1C1917 : Color.WHITE;
    }

    private static double lin(int v) {
        double c = v / 255.0;
        return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
    }

    /**
     * The background `w`×`h` on a `W`×`H` screen: covering it, `zoom` times
     * more than just enough, its point (`x`, `y`) at the middle, or as near
     * as covering the screen allows (no empty band).
     */
    static Matrix crop(float w, float h, float W, float H, double x, double y, double zoom) {
        float s = Math.max(W / w, H / h) * (float) Math.max(1, zoom);
        float dw = w * s, dh = h * s;
        float left = (float) clamp(W / 2 - x * dw, W - dw, 0);
        float top = (float) clamp(H / 2 - y * dh, H - dh, 0);
        Matrix m = new Matrix();
        m.setScale(s, s);
        m.postTranslate(left, top);
        return m;
    }

    private static int color(String hex, int fallback) {
        if (hex == null || !hex.matches("#[0-9a-fA-F]{6}")) return fallback;
        return 0xFF000000 | Integer.parseInt(hex.substring(1), 16);
    }

    private static double clamp(double v, double lo, double hi) {
        return Double.isNaN(v) ? lo : Math.max(lo, Math.min(hi, v));
    }
}
