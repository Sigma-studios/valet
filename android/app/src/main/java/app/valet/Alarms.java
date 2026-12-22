package app.valet;

import android.app.AlarmManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Bundle;
import android.os.SystemClock;
import android.os.UserManager;
import android.util.Log;
import android.webkit.CookieManager;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.util.ArrayList;
import java.util.List;
import java.util.TimeZone;

/**
 * The alarms to ring and the reminders to show: valet says which
 * (/calendar/alarms.json, the alerts of patterns marked to ring or to
 * notify, a week ahead) and the phone sets them, so they go off at their
 * minute, offline too. It asks with every look for new mail (every quarter of
 * an hour, see {@link Mail}), when a page opens, and every few hours in case
 * those stop. The last list is kept for restarts, without a network or
 * before the phone is unlocked.
 */
final class Alarms {
    private static final String TAG = "valet";
    private static final long HOUR = 3600_000L;
    private static long last;

    private Alarms() {}

    /**
     * What alarms need, where it can be read before the phone is first
     * unlocked after a restart: the list, the alarm screen's look, those
     * snoozed, and when valet last had its alarms in hand (`alive`).
     */
    static SharedPreferences kept(Context c) {
        SharedPreferences k = c.createDeviceProtectedStorageContext().getSharedPreferences("alarms", Context.MODE_PRIVATE);
        if (!k.contains("moved") && c.getSystemService(UserManager.class).isUserUnlocked()) {
            // Once, from where an older build kept them. (The background is fetched again.)
            SharedPreferences old = MainActivity.prefs(c);
            k.edit().putString("alarms", old.getString("alarms", "[]")).putString("look", old.getString("look", "{}"))
                .putInt("scheduled", old.getInt("scheduled", 0)).putLong("alive", System.currentTimeMillis()).putBoolean("moved", true).apply();
            old.edit().remove("alarms").remove("look").remove("look_media").remove("scheduled").apply();
            new File(c.getFilesDir(), "alarm-background").delete();
        }
        return k;
    }

    /** In the background; at most every ten minutes unless `now`. */
    static void refreshSoon(Context c, boolean now) {
        long t = System.currentTimeMillis();
        if (!now && t - last < 10 * 60_000L) return;
        last = t;
        Context app = c.getApplicationContext();
        new Thread(() -> refresh(app)).start();
    }

    /** Blocks: asks valet, then sets the alarms (the kept ones if valet can't be reached). */
    static void refresh(Context c) {
        SharedPreferences p = kept(c);
        String server = MainActivity.prefs(c).getString("server", null);
        if (server == null) return;
        try {
            String url = server + "/calendar/alarms.json?notify=1&tz=" + URLEncoder.encode(TimeZone.getDefault().getID(), "UTF-8");
            HttpURLConnection h = (HttpURLConnection) new URL(url).openConnection();
            String cookie = CookieManager.getInstance().getCookie(server);
            if (cookie != null) h.setRequestProperty("Cookie", cookie);
            h.setConnectTimeout(15_000);
            h.setReadTimeout(15_000);
            int code = h.getResponseCode();
            if (code == 401) {
                // Logged out: nothing rings. Said once, if something was to.
                if (!p.getBoolean("out", false) && new JSONArray(p.getString("alarms", "[]")).length() > 0) {
                    p.edit().putBoolean("out", true).apply();
                    AlarmReceiver.loggedOut(c);
                }
                p.edit().putString("alarms", "[]").apply();
                schedule(c, new JSONArray());
                return;
            }
            if (code != 200) throw new IOException("HTTP " + code);
            JSONObject got = new JSONObject(read(h.getInputStream()));
            JSONArray list = got.getJSONArray("alarms");
            if (p.getBoolean("out", false)) AlarmReceiver.loggedIn(c);
            p.edit().putString("alarms", list.toString()).remove("out").apply();
            schedule(c, list);
            look(c, server, got.optJSONObject("look"));
        } catch (Exception e) {
            Log.w(TAG, "alarms not refreshed: " + e);
            again(c);
        } finally {
            periodic(c);
        }
    }

    /** Sets the alarms kept, without asking valet. */
    static void again(Context c) {
        try {
            schedule(c, new JSONArray(kept(c).getString("alarms", "[]")));
        } catch (JSONException ignored) {
        }
    }

    /**
     * The phone started again: sets the snoozed alarms (Android forgets them
     * all), and sees to those whose time passed while it was off. One for an
     * event still to come, or only minutes late, rings now; the others are
     * told in a notification.
     */
    static synchronized void started(Context c) {
        SharedPreferences p = kept(c);
        long now = System.currentTimeMillis(), alive = p.getLong("alive", now);
        List<JSONObject> late = new ArrayList<>();
        try {
            JSONArray list = new JSONArray(p.getString("alarms", "[]"));
            for (int i = 0; i < list.length(); i++) {
                JSONObject a = list.getJSONObject(i);
                long at = a.getLong("at") * 1000;
                if (at > alive && at <= now) late.add(a);
            }
            JSONArray snoozed = new JSONArray(p.getString("snoozed", "[]")), still = new JSONArray();
            for (int i = 0; i < snoozed.length(); i++) {
                JSONObject a = snoozed.getJSONObject(i);
                if (a.getLong("at") * 1000 <= now) {
                    late.add(a);
                    continue;
                }
                still.put(a);
                ringAgain(c, a, a.getLong("at") * 1000);
            }
            p.edit().putString("snoozed", still.toString()).putLong("alive", now).apply();
            List<JSONObject> missed = new ArrayList<>();
            for (JSONObject a : late) {
                Object start = a.opt("start");
                boolean ahead = start instanceof Number && ((Number) start).longValue() * 1000 > now;
                if (a.optBoolean("notify")) AlarmReceiver.remind(c, about(a), a.getLong("at") * 1000);
                else if (ahead || now - a.getLong("at") * 1000 < 10 * 60_000L) ringAgain(c, a, now + 3000);
                else missed.add(a);
            }
            if (!missed.isEmpty()) AlarmReceiver.missed(c, missed);
            Log.i(TAG, "started: " + late.size() + " alarms passed meanwhile, " + missed.size() + " missed, " + still.length() + " snoozed");
        } catch (JSONException e) {
            Log.w(TAG, "alarms passed while off: " + e);
        }
    }

    private static void ringAgain(Context c, JSONObject a, long when) {
        int id = a.optInt("id", id(a));
        set(c, when, ring(c, again(id), about(a), a.optLong("at") * 1000, id));
    }

    /** Snoozed: rings again at `when`, after a restart too. */
    static synchronized void snooze(Context c, int id, Bundle about, long when) {
        set(c, when, ring(c, again(id), about, when, id));
        try {
            JSONObject a = new JSONObject().put("id", id).put("at", when / 1000).put("title", about.getString("title"));
            if (about.getString("day") != null) a.put("start", about.getString("day"));
            else if (about.getLong("start") > 0) a.put("start", about.getLong("start") / 1000);
            snoozed(c, id, a);
        } catch (JSONException e) {
            Log.w(TAG, "snooze not kept: " + e);
        }
    }

    /** An alarm rang (or was stopped): it's no longer snoozed, and all until now are seen to. */
    static synchronized void rang(Context c, int id) {
        try {
            snoozed(c, id, null);
        } catch (JSONException e) {
            Log.w(TAG, "snoozed: " + e);
        }
        kept(c).edit().putLong("alive", System.currentTimeMillis()).apply();
    }

    /** The snoozed alarms kept, with `a` in place of `id`'s (null: without it). */
    private static void snoozed(Context c, int id, JSONObject a) throws JSONException {
        SharedPreferences p = kept(c);
        JSONArray before = new JSONArray(p.getString("snoozed", "[]")), after = new JSONArray();
        for (int i = 0; i < before.length(); i++) if (before.getJSONObject(i).optInt("id") != id) after.put(before.getJSONObject(i));
        if (a != null) after.put(a);
        p.edit().putString("snoozed", after.toString()).apply();
    }

    /** The alarm's own number, the same each time it's set: two at one minute are two alarms. */
    private static int id(JSONObject a) {
        return 1 + ((a.optString("title") + "|" + a.opt("start") + "|" + a.optLong("at")).hashCode() & 0x0FFFFFFF);
    }

    /** The request code of alarm `id` ringing again (the actions on it take id * 4 + 1 and + 2). */
    private static int again(int id) {
        return id * 4 + 3;
    }

    /** The event, to say what the alarm is for: its start, an instant or (all day) a date. */
    private static Bundle about(JSONObject a) {
        Bundle about = new Bundle();
        about.putString("title", a.optString("title"));
        Object start = a.opt("start");
        if (start instanceof Number) about.putLong("start", ((Number) start).longValue() * 1000);
        if (start instanceof String) about.putString("day", (String) start);
        if (a.optBoolean("notify")) about.putBoolean("notify", true);
        return about;
    }

    /**
     * The alarm screen's look (Settings → Alarm screen), kept for alarms
     * offline, and its background, fetched again only when it changes.
     */
    private static void look(Context c, String server, JSONObject look) {
        SharedPreferences p = kept(c);
        if (look == null) return;
        p.edit().putString("look", look.toString()).apply();
        JSONObject media = look.optJSONObject("media");
        File file = background(c);
        if (media == null) {
            if (file.delete()) p.edit().remove("look_media").apply();
            return;
        }
        long v = media.optLong("v");
        if (v == p.getLong("look_media", -1) && file.exists()) return;
        File part = new File(file.getPath() + ".part");
        try {
            HttpURLConnection h = (HttpURLConnection) new URL(server + media.optString("url")).openConnection();
            String cookie = CookieManager.getInstance().getCookie(server);
            if (cookie != null) h.setRequestProperty("Cookie", cookie);
            h.setConnectTimeout(15_000);
            h.setReadTimeout(60_000);
            if (h.getResponseCode() != 200) throw new IOException("HTTP " + h.getResponseCode());
            try (InputStream in = h.getInputStream(); OutputStream out = new FileOutputStream(part)) {
                byte[] buf = new byte[65536];
                for (int n; (n = in.read(buf)) > 0; ) out.write(buf, 0, n);
            }
            if (!part.renameTo(file)) throw new IOException("can't keep " + file);
            p.edit().putLong("look_media", v).apply();
            Log.i(TAG, "alarm background " + v + " kept");
        } catch (Exception e) {
            part.delete();
            Log.w(TAG, "alarm background not fetched: " + e);
        }
    }

    /** Where the alarm screen's background is kept. */
    static File background(Context c) {
        return new File(c.createDeviceProtectedStorageContext().getFilesDir(), "alarm-background");
    }

    static String read(InputStream in) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buf = new byte[8192];
        for (int n; (n = in.read(buf)) > 0; ) out.write(buf, 0, n);
        return out.toString("UTF-8");
    }

    /** Replaces the alarms set before with `list` (those still to come). */
    static synchronized void schedule(Context c, JSONArray list) throws JSONException {
        AlarmManager am = c.getSystemService(AlarmManager.class);
        SharedPreferences p = kept(c);
        for (int i = 0, n = p.getInt("scheduled", 0); i < n; i++) am.cancel(ring(c, i, new Bundle(), 0, 0));
        long now = System.currentTimeMillis();
        int n = 0;
        for (int i = 0; i < list.length() && n < 100; i++) {
            JSONObject a = list.getJSONObject(i);
            long at = a.getLong("at") * 1000;
            if (at <= now) continue;
            PendingIntent pi = ring(c, n, about(a), at, id(a));
            if (a.optBoolean("notify")) setQuiet(c, at, pi);
            else set(c, at, pi);
            n++;
        }
        p.edit().putInt("scheduled", n).putLong("alive", now).apply();
        Log.i(TAG, n + " alarms set");
    }

    private static PendingIntent ring(Context c, int code, Bundle about, long at, int id) {
        Intent i = new Intent(c, AlarmReceiver.class).setAction(AlarmReceiver.RING).putExtras(about).putExtra("at", at).putExtra("id", id);
        return PendingIntent.getBroadcast(c, code, i, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    /** At its minute, waking the phone (the clock in the status bar shows it). */
    static void set(Context c, long at, PendingIntent pi) {
        AlarmManager am = c.getSystemService(AlarmManager.class);
        Intent show = new Intent(c, MainActivity.class).putExtra("page", "/calendar");
        PendingIntent showing = PendingIntent.getActivity(c, 0, show, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        try {
            am.setAlarmClock(new AlarmManager.AlarmClockInfo(at, showing), pi);
        } catch (SecurityException e) {
            // Exact alarms refused (Android 12, permission off): within minutes.
            am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi);
        }
    }

    /** A reminder: at its minute too, but not shown as the phone's next alarm. */
    static void setQuiet(Context c, long at, PendingIntent pi) {
        AlarmManager am = c.getSystemService(AlarmManager.class);
        try {
            am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi);
        } catch (SecurityException e) {
            am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi);
        }
    }

    /** Events change elsewhere too: look again every few hours. */
    private static void periodic(Context c) {
        Intent i = new Intent(c, RefreshReceiver.class).setAction(RefreshReceiver.PERIODIC);
        PendingIntent pi = PendingIntent.getBroadcast(c, 1, i, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        c.getSystemService(AlarmManager.class).setInexactRepeating(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + 3 * HOUR, 3 * HOUR, pi);
    }
}
