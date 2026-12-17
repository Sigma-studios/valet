package app.valet;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.util.Log;
import android.webkit.CookieManager;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.net.HttpURLConnection;
import java.net.SocketTimeoutException;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * A connection held to valet (/app/events), so the phone learns at once
 * that what its alarms come from changed, that mail came in, or that mail
 * was read elsewhere (its notification then goes): as Google's
 * push would tell it, without Google. valet only says what changed; the
 * phone then asks as it always has (alarms.json, new.json).
 *
 * A foreground service ("Connected to valet", a silent notification that
 * can be hidden), which Android lets keep the network while the phone sleeps
 * once valet's battery use is Unrestricted. valet pings the connection as
 * often as the phone asks, which it learns per kind of network (Wi-Fi,
 * mobile data): as long as the network keeps a quiet connection, up to 9
 * minutes. It reconnects as soon as the network changes. The look every
 * quarter of an hour ({@link MailReceiver}) stays, for when the connection
 * is down, and finds a connection the network dropped without a word.
 */
public class LinkService extends Service {
    private static final String TAG = "valet";
    private static final String CHANNEL = "link";
    private static final int NOTE = 0x5a1e7;
    /** Seconds between pings, at most and at least. */
    private static final int LONGEST = 540, SHORTEST = 120;
    private static final long DAY = 86_400_000L;

    /** The running one (same process), to poke without asking Android. */
    private static volatile LinkService running;

    private final Object wakeup = new Object();
    private final ExecutorService work = Executors.newSingleThreadExecutor();
    private volatile boolean on;
    private volatile HttpURLConnection current;
    /** When valet was last heard (wall clock: it runs while the phone sleeps), and the ping asked then. */
    private volatile long heard;
    private volatile int ping = LONGEST;
    private volatile String transport;
    /** The connection was found dead by the watchdog: the network drops quiet ones sooner. */
    private volatile boolean quietDrop;
    private ConnectivityManager.NetworkCallback callback;

    /**
     * Keeps it going: starts it, or pokes the running one (which reconnects
     * now if it was waiting, or drops a connection gone quiet). From the
     * background Android may refuse to start it (battery use not
     * Unrestricted): then nothing, the quarter-hourly look carries on.
     */
    static void keep(Context c, boolean fromApp) {
        SharedPreferences p = MainActivity.prefs(c);
        if (p.getString("server", null) == null) return;
        if (fromApp) p.edit().remove("link_out").apply();
        // Logged out: it waits for the app to be used again.
        else if (p.getBoolean("link_out", false)) return;
        LinkService s = running;
        if (s != null) {
            s.poke();
            return;
        }
        try {
            c.startForegroundService(new Intent(c, LinkService.class));
        } catch (Exception e) {
            Log.i(TAG, "link not started: " + e);
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        try {
            if (Build.VERSION.SDK_INT >= 34) startForeground(NOTE, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
            else startForeground(NOTE, notification());
        } catch (Exception e) {
            Log.w(TAG, "link not in the foreground: " + e);
            stopSelf();
            return START_NOT_STICKY;
        }
        if (!on) {
            on = true;
            running = this;
            watchNetwork();
            new Thread(this::loop, "valet-link").start();
        } else {
            poke();
        }
        return START_STICKY;
    }

    /** Reconnects now if waiting; drops the connection if valet went quiet longer than its pings allow. */
    void poke() {
        HttpURLConnection h = current;
        if (h == null) {
            synchronized (wakeup) {
                wakeup.notifyAll();
            }
        } else if (System.currentTimeMillis() - heard > (ping + 60) * 1000L) {
            Log.i(TAG, "link quiet for " + (System.currentTimeMillis() - heard) / 1000 + " s: connecting again");
            quietDrop = true;
            h.disconnect();
        }
    }

    private void loop() {
        int failures = 0;
        while (on) {
            String t = transport();
            if (t == null) {
                // No network: the callback wakes it when one comes.
                pause(15 * 60);
                continue;
            }
            transport = t;
            ping = pingFor(t);
            SharedPreferences p = MainActivity.prefs(this);
            String server = p.getString("server", null);
            if (server == null) break;
            long began = System.currentTimeMillis();
            boolean streaming = false, timedOut = false;
            quietDrop = false;
            try {
                HttpURLConnection h = (HttpURLConnection) new URL(server + "/app/events?ping=" + ping).openConnection();
                String cookie = CookieManager.getInstance().getCookie(server);
                if (cookie != null) h.setRequestProperty("Cookie", cookie);
                h.setRequestProperty("Accept", "text/event-stream");
                h.setConnectTimeout(15_000);
                // Two pings missed: the connection is gone (counted while awake; the watchdog counts asleep).
                h.setReadTimeout((2 * ping + 30) * 1000);
                current = h;
                int code = h.getResponseCode();
                if (code == 401) {
                    Log.i(TAG, "link: logged out");
                    p.edit().putBoolean("link_out", true).apply();
                    break;
                }
                if (code != 200) throw new java.io.IOException("HTTP " + code);
                streaming = true;
                heard = System.currentTimeMillis();
                BufferedReader r = new BufferedReader(new InputStreamReader(h.getInputStream(), StandardCharsets.UTF_8));
                String event = null;
                for (String line; on && (line = r.readLine()) != null; ) {
                    heard = System.currentTimeMillis();
                    if (line.startsWith("event:")) {
                        event = line.substring(6).trim();
                    } else if (line.startsWith("data:")) {
                        String data = line.substring(5).trim();
                        if ("hello".equals(event)) {
                            // Connected: what changed while it wasn't.
                            failures = 0;
                            Log.i(TAG, "link up, ping " + ping + " s on " + t);
                            fetch(true, true);
                        } else if ("changed".equals(event)) {
                            fetch(data.contains("alarms"), data.contains("mail") || data.contains("read"));
                        }
                        event = null;
                    }
                }
            } catch (SocketTimeoutException e) {
                timedOut = streaming;
            } catch (Exception e) {
                if (on) Log.i(TAG, "link down: " + e);
            } finally {
                HttpURLConnection h = current;
                current = null;
                if (h != null) h.disconnect();
            }
            if (!on) break;
            long lived = System.currentTimeMillis() - began;
            // (Not Unrestricted, the phone asleep cuts it off whatever the pings: nothing to learn.)
            boolean free = getSystemService(PowerManager.class).isIgnoringBatteryOptimizations(getPackageName());
            if ((timedOut || quietDrop) && free && t.equals(transport())) shorten(t);
            // A connection that lasted: again at once (valet restarted, the network changed); else wait longer each time.
            failures = lived > 60_000 ? 0 : failures + 1;
            if (failures > 0) pause(Math.min(300, 5 << Math.min(failures - 1, 6)));
        }
        stopSelf();
    }

    /** What valet said changed, fetched with the phone kept awake meanwhile. */
    private void fetch(boolean alarms, boolean mail) {
        if (!alarms && !mail) return;
        PowerManager.WakeLock w = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "valet:link");
        w.acquire(60_000);
        work.execute(() -> {
            try {
                if (mail) Mail.check(this);
                if (alarms) Alarms.refresh(this);
            } finally {
                if (w.isHeld()) w.release();
            }
        });
    }

    private void pause(int seconds) {
        synchronized (wakeup) {
            try {
                wakeup.wait(seconds * 1000L);
            } catch (InterruptedException ignored) {
            }
        }
    }

    /** "wifi", "cell", "other", or null without a network. */
    private String transport() {
        ConnectivityManager cm = getSystemService(ConnectivityManager.class);
        Network n = cm.getActiveNetwork();
        NetworkCapabilities caps = n == null ? null : cm.getNetworkCapabilities(n);
        if (caps == null) return null;
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) || caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) return "wifi";
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) return "cell";
        return "other";
    }

    /** The ping for this kind of network; after a day without drops, a minute longer (up to the longest). */
    private int pingFor(String t) {
        SharedPreferences p = MainActivity.prefs(this);
        int s = p.getInt("ping_" + t, LONGEST);
        long since = p.getLong("ping_since_" + t, 0);
        if (s < LONGEST && System.currentTimeMillis() - since > DAY) {
            s = Math.min(LONGEST, s + 60);
            p.edit().putInt("ping_" + t, s).putLong("ping_since_" + t, System.currentTimeMillis()).apply();
        }
        return s;
    }

    /** This network dropped a quiet connection: pings a third sooner (not under two minutes). */
    private void shorten(String t) {
        SharedPreferences p = MainActivity.prefs(this);
        int s = Math.max(SHORTEST, p.getInt("ping_" + t, LONGEST) * 2 / 3);
        p.edit().putInt("ping_" + t, s).putLong("ping_since_" + t, System.currentTimeMillis()).apply();
        Log.i(TAG, "link dropped quietly on " + t + ": ping every " + s + " s");
    }

    /** Another network (Wi-Fi to mobile data, say): reconnect on it now. */
    private void watchNetwork() {
        ConnectivityManager cm = getSystemService(ConnectivityManager.class);
        callback = new ConnectivityManager.NetworkCallback() {
            private Network last;

            @Override
            public void onAvailable(Network n) {
                if (n.equals(last)) return;
                last = n;
                HttpURLConnection h = current;
                if (h != null) h.disconnect();
                synchronized (wakeup) {
                    wakeup.notifyAll();
                }
            }

            @Override
            public void onLost(Network n) {
                if (!n.equals(last)) return;
                last = null;
                HttpURLConnection h = current;
                if (h != null) h.disconnect();
            }
        };
        cm.registerDefaultNetworkCallback(callback);
    }

    private Notification notification() {
        NotificationManager nm = getSystemService(NotificationManager.class);
        NotificationChannel ch = new NotificationChannel(CHANNEL, "Connection to valet", NotificationManager.IMPORTANCE_MIN);
        ch.setDescription("Shown while valet keeps a connection, so changes to alarms and new mail reach this phone at once; it can be hidden");
        ch.setShowBadge(false);
        nm.createNotificationChannel(ch);
        Intent open = new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        return new Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle("Connected to valet")
            .setContentText("Alarms and new mail reach this phone at once")
            .setOngoing(true)
            .setShowWhen(false)
            .setGroup("link")
            .setContentIntent(PendingIntent.getActivity(this, NOTE, open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT))
            .build();
    }

    @Override
    public void onDestroy() {
        on = false;
        if (running == this) running = null;
        if (callback != null) getSystemService(ConnectivityManager.class).unregisterNetworkCallback(callback);
        HttpURLConnection h = current;
        if (h != null) h.disconnect();
        synchronized (wakeup) {
            wakeup.notifyAll();
        }
        work.shutdown();
        super.onDestroy();
    }
}
