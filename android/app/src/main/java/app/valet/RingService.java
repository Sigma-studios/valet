package app.valet;

import android.app.KeyguardManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaPlayer;
import android.media.Ringtone;
import android.media.RingtoneManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.os.UserManager;
import android.os.VibrationAttributes;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.provider.Settings;
import android.util.Log;

import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.Map;

/**
 * An alarm ringing, as a clock app rings: this service plays the alarm sound
 * (on the alarm stream, so through Do Not Disturb's "alarms" and whatever
 * the ringer mode) and vibrates, itself, until the alarm is stopped, snoozed,
 * or has rung ten minutes. Its notification only shows the alarm (full
 * screen over the lock screen) and makes no sound of its own: Android may
 * silence a notification (it once did, bundling an alarm with unread mail),
 * but not this.
 */
public class RingService extends Service {
    private static final String TAG = "valet";
    static final String RING = "app.valet.RING";
    static final String STOP = "app.valet.STOP";
    /** Silent: the sound and the vibration are the service's. */
    static final String CHANNEL = "ringing";
    private static final long MINUTE = 60_000L;
    /** Nobody there: an alarm stops by itself after this long. */
    static final long LONGEST = 10 * MINUTE;
    private static final long[] PATTERN = {0, 800, 400, 800, 1200};
    private static final AudioAttributes ALARM = new AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_ALARM).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build();

    private final Handler handler = new Handler(Looper.getMainLooper());
    /** The alarms ringing, by id, oldest first; the notification in front is the newest's. */
    private final LinkedHashMap<Integer, Intent> ringing = new LinkedHashMap<>();
    private final Map<Integer, Object> tokens = new HashMap<>();
    private int front = -1;
    private MediaPlayer player;
    private Ringtone tone;
    private Vibrator vibrator;
    private AudioFocusRequest focus;
    private PowerManager.WakeLock wake;

    /** From an alarm going off: rings it. False if Android refused the service (the caller rings another way). */
    static boolean ring(Context c, Intent alarm) {
        Intent i = new Intent(c, RingService.class).setAction(RING).putExtras(alarm);
        try {
            c.startForegroundService(i);
            return true;
        } catch (Exception e) {
            Log.w(TAG, "alarm service not started: " + e);
            return false;
        }
    }

    /** Stops alarm `id` ringing, if it does (stopped, snoozed, or rung long enough). */
    static void stop(Context c, int id) {
        try {
            c.startService(new Intent(c, RingService.class).setAction(STOP).putExtra("id", id));
        } catch (Exception e) {
            // Not running, so nothing rings: Android won't start it from the background just to stop.
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String action = intent == null || intent.getAction() == null ? "" : intent.getAction();
        if (RING.equals(action)) {
            start(intent);
        } else if (STOP.equals(action)) {
            end(intent.getIntExtra("id", 0));
        } else if (ringing.isEmpty()) {
            // Restarted by Android with nothing to ring.
            stopSelf();
        }
        return START_NOT_STICKY;
    }

    private void start(Intent alarm) {
        int id = alarm.getIntExtra("id", 0);
        ringing.remove(id);
        ringing.put(id, alarm);
        Notification n = notification(alarm);
        // Foreground at once (Android allows a few seconds), on the newest alarm's notification.
        try {
            if (Build.VERSION.SDK_INT >= 34) startForeground(id, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SYSTEM_EXEMPTED);
            else startForeground(id, n);
        } catch (Exception e) {
            // Refused (it shouldn't be, for an exact alarm): the notification rings instead.
            Log.w(TAG, "alarm service not in the foreground: " + e);
            ringing.remove(id);
            AlarmReceiver.ringByNotification(this, id, AlarmReceiver.about(alarm), alarm.getLongExtra("at", System.currentTimeMillis()));
            if (ringing.isEmpty()) stopSelf();
            return;
        }
        if (front >= 0 && front != id && ringing.containsKey(front)) {
            // The older alarm's notification stays, no longer the service's.
            getSystemService(NotificationManager.class).notify(front, notification(ringing.get(front)));
        }
        front = id;
        sound();
        handler.removeCallbacksAndMessages(id(id));
        handler.postAtTime(() -> end(id), id(id), SystemClock.uptimeMillis() + LONGEST);
        screen(alarm);
    }

    /** One alarm stops; the sound stops with the last. */
    private void end(int id) {
        ringing.remove(id);
        handler.removeCallbacksAndMessages(id(id));
        tokens.remove(id);
        NotificationManager nm = getSystemService(NotificationManager.class);
        nm.cancel(id);
        if (ringing.isEmpty()) {
            silence();
            stopForeground(STOP_FOREGROUND_REMOVE);
            front = -1;
            stopSelf();
        } else if (id == front) {
            Integer newest = null;
            for (Integer k : ringing.keySet()) newest = k;
            front = newest;
            Notification n = notification(ringing.get(front));
            if (Build.VERSION.SDK_INT >= 34) startForeground(front, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SYSTEM_EXEMPTED);
            else startForeground(front, n);
            // Two at once: the other's turn on the alarm screen.
            screen(ringing.get(front));
        }
    }

    /** What tells alarm `id`'s end from the others' in the handler (which compares by reference). */
    private Object id(int id) {
        return tokens.computeIfAbsent(id, k -> new Object());
    }

    /**
     * What shows: the alarm, with Stop and Snooze, full screen when the phone
     * is locked or asleep (a banner while in use). In a group of its own, so
     * Android never bundles it with other notifications of valet's.
     */
    private Notification notification(Intent alarm) {
        NotificationManager nm = getSystemService(NotificationManager.class);
        NotificationChannel ch = new NotificationChannel(CHANNEL, "Alarms ringing", NotificationManager.IMPORTANCE_HIGH);
        ch.setDescription("Alarms of the patterns set to ring; valet plays their sound itself");
        ch.setSound(null, null);
        ch.enableVibration(false);
        ch.setBypassDnd(true);
        ch.setLockscreenVisibility(Notification.VISIBILITY_PUBLIC);
        nm.createNotificationChannel(ch);

        int id = alarm.getIntExtra("id", 0);
        long at = alarm.getLongExtra("at", System.currentTimeMillis());
        Bundle about = AlarmReceiver.about(alarm);
        PendingIntent full = PendingIntent.getActivity(this, id, screenIntent(alarm), PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        String when = AlarmReceiver.when(about, System.currentTimeMillis());
        String clock = AlarmReceiver.clock(this, about, at);
        Notification.Builder b = new Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_alarm)
            .setContentTitle(AlarmReceiver.title(about))
            .setContentText(when.isEmpty() ? clock : clock + " · " + when)
            .setCategory(Notification.CATEGORY_ALARM)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setOngoing(true)
            .setGroup("alarm-" + id)
            .setFullScreenIntent(full, true)
            .setContentIntent(full)
            // Swiped away (Android lets one, from 14): it stops, rather than ringing on unseen.
            .setDeleteIntent(AlarmReceiver.action(this, AlarmReceiver.STOP, id, about, at))
            .addAction(new Notification.Action.Builder(null, "Stop", AlarmReceiver.action(this, AlarmReceiver.STOP, id, about, at)).build())
            .addAction(new Notification.Action.Builder(null, "Snooze " + Look.minutes(Look.of(this).snoozeMinutes), AlarmReceiver.action(this, AlarmReceiver.SNOOZE, id, about, at)).build());
        if (Build.VERSION.SDK_INT >= 31) b.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        return b.build();
    }

    private Intent screenIntent(Intent alarm) {
        return new Intent(this, RingActivity.class).putExtras(alarm)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_USER_ACTION);
    }

    /**
     * Locked or asleep: the alarm screen, from here too, in case the full
     * screen notification isn't allowed (Android may refuse this as well).
     */
    private void screen(Intent alarm) {
        boolean locked = getSystemService(KeyguardManager.class).isKeyguardLocked();
        boolean asleep = !getSystemService(PowerManager.class).isInteractive();
        if (!locked && !asleep) return;
        try {
            startActivity(screenIntent(alarm));
        } catch (Exception e) {
            Log.w(TAG, "alarm screen not opened: " + e);
        }
    }

    /** The alarm sound, looping, and the vibration, until silenced. Music pauses meanwhile. */
    private void sound() {
        if (player != null || tone != null) return;
        if (wake == null) {
            wake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "valet:alarm");
            wake.setReferenceCounted(false);
        }
        wake.acquire(LONGEST + MINUTE);
        AudioManager audio = getSystemService(AudioManager.class);
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT).setAudioAttributes(ALARM).build();
        audio.requestAudioFocus(focus);

        // One the phone's own files hold can't be read before it is first
        // unlocked: Android keeps a copy, played as the default.
        Uri uri = getSystemService(UserManager.class).isUserUnlocked() ? alarmSound() : Settings.System.DEFAULT_ALARM_ALERT_URI;
        try {
            MediaPlayer mp = new MediaPlayer();
            mp.setAudioAttributes(ALARM);
            mp.setDataSource(this, uri);
            mp.setLooping(true);
            mp.setOnErrorListener((p, what, extra) -> {
                Log.w(TAG, "alarm sound failed: " + what + "/" + extra);
                p.release();
                if (player == p) player = null;
                fallbackTone(uri);
                return true;
            });
            mp.prepare();
            mp.start();
            player = mp;
        } catch (Exception e) {
            Log.w(TAG, "alarm sound not played: " + e);
            fallbackTone(uri);
        }

        if (Build.VERSION.SDK_INT >= 31) vibrator = getSystemService(VibratorManager.class).getDefaultVibrator();
        else vibrator = getSystemService(Vibrator.class);
        if (vibrator != null && vibrator.hasVibrator()) {
            VibrationEffect effect = VibrationEffect.createWaveform(PATTERN, 0);
            if (Build.VERSION.SDK_INT >= 33) vibrator.vibrate(effect, VibrationAttributes.createForUsage(VibrationAttributes.USAGE_ALARM));
            else vibrator.vibrate(effect, ALARM);
        }
        Log.i(TAG, "alarm ringing");
    }

    /** The phone's alarm sound; its ringtone, or its notification sound, if it has none. */
    private Uri alarmSound() {
        for (int type : new int[] {RingtoneManager.TYPE_ALARM, RingtoneManager.TYPE_RINGTONE, RingtoneManager.TYPE_NOTIFICATION}) {
            Uri u = RingtoneManager.getActualDefaultRingtoneUri(this, type);
            if (u != null) return u;
        }
        return RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM);
    }

    private void fallbackTone(Uri uri) {
        try {
            Ringtone t = RingtoneManager.getRingtone(this, uri);
            if (t == null) return;
            t.setAudioAttributes(ALARM);
            if (Build.VERSION.SDK_INT >= 28) t.setLooping(true);
            t.play();
            tone = t;
        } catch (Exception e) {
            Log.w(TAG, "alarm tone not played: " + e);
        }
    }

    private void silence() {
        handler.removeCallbacksAndMessages(null);
        if (player != null) {
            try {
                player.stop();
            } catch (Exception ignored) {
            }
            player.release();
            player = null;
        }
        if (tone != null) {
            tone.stop();
            tone = null;
        }
        if (vibrator != null) {
            vibrator.cancel();
            vibrator = null;
        }
        if (focus != null) {
            getSystemService(AudioManager.class).abandonAudioFocusRequest(focus);
            focus = null;
        }
        if (wake != null && wake.isHeld()) wake.release();
    }

    @Override
    public void onDestroy() {
        silence();
        super.onDestroy();
    }
}
