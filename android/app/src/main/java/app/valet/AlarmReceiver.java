package app.valet;

import android.app.AlarmManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.media.AudioAttributes;
import android.media.RingtoneManager;
import android.os.Bundle;
import android.text.format.DateFormat;

import org.json.JSONObject;

import java.time.Instant;
import java.time.LocalDate;
import java.time.ZoneId;
import java.time.format.DateTimeFormatter;
import java.util.Date;
import java.util.List;
import java.util.Locale;

/**
 * An alarm going off: {@link RingService} rings it (the alarm sound, through
 * Do Not Disturb's "alarms", and vibration) until stopped or snoozed (for the
 * length set in valet, or one picked on the alarm screen), shown full screen
 * over the lock screen when allowed. Should Android refuse the service, a
 * notification that keeps ringing does instead. Or, for patterns set to
 * notify, a plain notification (a birthday, tomorrow).
 */
public class AlarmReceiver extends BroadcastReceiver {
    static final String RING = "app.valet.RING";
    static final String STOP = "app.valet.STOP";
    static final String SNOOZE = "app.valet.SNOOZE";
    private static final String CHANNEL = "alarms";
    private static final String REMINDERS = "reminders";
    private static final long MINUTE = 60_000L;

    @Override
    public void onReceive(Context c, Intent intent) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        Bundle about = about(intent);
        long at = intent.getLongExtra("at", System.currentTimeMillis());
        int id = intent.getIntExtra("id", (int) (at / MINUTE % 1_000_000) + 1);
        String action = intent.getAction() == null ? "" : intent.getAction();
        switch (action) {
            case RING:
                Alarms.rang(c, id);
                if (about.getBoolean("notify")) {
                    remind(c, about, at);
                    break;
                }
                // Nobody there: it stops by itself after ten minutes (the service sees to it too).
                c.getSystemService(AlarmManager.class).set(AlarmManager.RTC_WAKEUP, System.currentTimeMillis() + RingService.LONGEST, action(c, STOP, id, about, at));
                Intent alarm = new Intent().putExtras(about).putExtra("id", id).putExtra("at", at);
                if (!RingService.ring(c, alarm)) ringByNotification(c, id, about, at);
                break;
            case STOP:
                Alarms.rang(c, id);
                unstop(c, id, about, at);
                nm.cancel(id);
                RingService.stop(c, id);
                break;
            case SNOOZE:
                unstop(c, id, about, at);
                nm.cancel(id);
                RingService.stop(c, id);
                // The length picked from the alarm screen's list, else the one set for Snooze.
                int minutes = intent.getIntExtra("minutes", 0);
                if (minutes <= 0) minutes = Look.of(c).snoozeMinutes;
                Alarms.snooze(c, id, about, System.currentTimeMillis() + minutes * MINUTE);
                break;
            default:
                break;
        }
    }

    /** It no longer rings: nor will it have to stop by itself (snoozed, it would stop the next ring). */
    private static void unstop(Context c, int id, Bundle about, long at) {
        c.getSystemService(AlarmManager.class).cancel(action(c, STOP, id, about, at));
    }

    /** The event an alarm is for, from its intent: title, start (ms, 0 if unknown) or day (all day). */
    static Bundle about(Intent i) {
        Bundle b = new Bundle();
        b.putString("title", i.getStringExtra("title"));
        b.putLong("start", i.getLongExtra("start", 0));
        b.putString("day", i.getStringExtra("day"));
        b.putBoolean("notify", i.getBooleanExtra("notify", false));
        return b;
    }

    static String title(Bundle about) {
        String t = about.getString("title");
        return t == null || t.isEmpty() ? "Alarm" : t;
    }

    /** The event's time, to show big: its start ("14:30"), "All day", or the alarm's own if unknown. */
    static String clock(Context c, Bundle about, long at) {
        if (about.getString("day") != null) return "All day";
        long start = about.getLong("start");
        return DateFormat.getTimeFormat(c).format(new Date(start > 0 ? start : at));
    }

    /** When the event is, from `now`: "In 12 minutes", "Started 5 minutes ago", with its day unless today. */
    static String when(Bundle about, long now) {
        ZoneId zone = ZoneId.systemDefault();
        LocalDate today = LocalDate.now(zone);
        String day = about.getString("day");
        if (day != null) return day(LocalDate.parse(day), today);
        long start = about.getLong("start");
        if (start == 0) return "";
        long m = Math.round((start - now) / (double) MINUTE);
        String rel = m == 0 ? "Now" : m > 0 ? "In " + span(m) : "Started " + span(-m) + " ago";
        LocalDate d = Instant.ofEpochMilli(start).atZone(zone).toLocalDate();
        return d.equals(today) ? rel : rel + " · " + day(d, today);
    }

    private static String span(long m) {
        if (m < 60) return m + (m == 1 ? " minute" : " minutes");
        long h = m / 60;
        if (h < 24) return h + (h == 1 ? " hour" : " hours") + (m % 60 > 0 ? " " + m % 60 + " min" : "");
        long d = Math.round(m / 1440.0);
        return d + (d == 1 ? " day" : " days");
    }

    static String day(LocalDate d, LocalDate today) {
        if (d.equals(today)) return "Today";
        if (d.equals(today.plusDays(1))) return "Tomorrow";
        if (d.equals(today.minusDays(1))) return "Yesterday";
        return d.format(DateTimeFormatter.ofPattern("EEE d MMM", Locale.getDefault()));
    }

    static PendingIntent action(Context c, String action, int id, Bundle about, long at) {
        Intent i = new Intent(c, AlarmReceiver.class).setAction(action).putExtras(about).putExtra("id", id).putExtra("at", at);
        return PendingIntent.getBroadcast(c, id * 4 + (STOP.equals(action) ? 1 : 2), i, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    /** A reminder: shown like a message, no sound beyond the channel's own; a tap opens the calendar. */
    static void remind(Context c, Bundle about, long at) {
        reminders(c);
        String when = when(about, System.currentTimeMillis());
        String text = about.getString("day") != null ? when : when.isEmpty() ? clock(c, about, at) : clock(c, about, at) + " · " + when;
        String tag = title(about) + "@" + at;
        Intent open = new Intent(c, MainActivity.class).putExtra("page", "/calendar").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        Notification.Builder n = new Notification.Builder(c, REMINDERS)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle(title(about))
            .setContentText(text)
            .setCategory(Notification.CATEGORY_REMINDER)
            .setShowWhen(true)
            .setAutoCancel(true)
            .setContentIntent(PendingIntent.getActivity(c, tag.hashCode(), open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        Shade.post(c, REMINDERS, "reminders", "Reminders", R.drawable.ic_notify, "/calendar", tag, n);
    }

    private static void reminders(Context c) {
        NotificationChannel ch = new NotificationChannel(REMINDERS, "Reminders", NotificationManager.IMPORTANCE_DEFAULT);
        ch.setDescription("Alerts of the patterns set to notify, like birthdays; alarms missed while the phone was off");
        c.getSystemService(NotificationManager.class).createNotificationChannel(ch);
    }

    /** The alarms (as valet lists them) whose time passed while the phone was off, too long ago to ring now. */
    static void missed(Context c, List<JSONObject> alarms) {
        LocalDate today = LocalDate.now();
        Notification.InboxStyle lines = new Notification.InboxStyle();
        String first = null;
        for (JSONObject a : alarms) {
            Object start = a.opt("start");
            String when;
            if (start instanceof String) {
                when = day(LocalDate.parse((String) start), today);
            } else {
                long t = (start instanceof Number ? ((Number) start).longValue() : a.optLong("at")) * 1000;
                LocalDate d = Instant.ofEpochMilli(t).atZone(ZoneId.systemDefault()).toLocalDate();
                when = (d.equals(today) ? "" : day(d, today) + " ") + DateFormat.getTimeFormat(c).format(new Date(t));
            }
            String title = a.optString("title");
            String line = when + " · " + (title.isEmpty() ? "Alarm" : title);
            if (first == null) first = line;
            lines.addLine(line);
        }
        int n = alarms.size();
        say(c, "missed", n == 1 ? "An alarm was missed while the phone was off" : n + " alarms were missed while the phone was off",
            n == 1 ? first : first + "…", lines, "/calendar");
    }

    /** Nothing will ring until one logs in again. */
    static void loggedOut(Context c) {
        String text = "You're logged out of valet. Log in for your events to ring again.";
        say(c, "logged-out", "Alarms are off", text, new Notification.BigTextStyle().bigText(text), "/calendar");
    }

    static void loggedIn(Context c) {
        c.getSystemService(NotificationManager.class).cancel("logged-out", 0);
    }

    /** About the alarms themselves; a tap opens `page`. */
    private static void say(Context c, String tag, String title, String text, Notification.Style style, String page) {
        reminders(c);
        Intent open = new Intent(c, MainActivity.class).putExtra("page", page).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        c.getSystemService(NotificationManager.class).notify(tag, 0, new Notification.Builder(c, REMINDERS)
            .setSmallIcon(R.drawable.ic_alarm)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(style)
            .setCategory(Notification.CATEGORY_REMINDER)
            .setAutoCancel(true)
            // A group of its own: never bundled, and silenced, by Android.
            .setGroup("alarms-" + tag)
            .setContentIntent(PendingIntent.getActivity(c, tag.hashCode(), open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT))
            .build());
    }

    /**
     * When the service can't ring: a notification that rings on its own
     * channel, in a group of its own (Android silences what it bundles).
     */
    static void ringByNotification(Context c, int id, Bundle about, long at) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        NotificationChannel ch = new NotificationChannel(CHANNEL, "Alarms", NotificationManager.IMPORTANCE_HIGH);
        ch.setDescription("Alerts of the patterns set to ring");
        AudioAttributes alarm = new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build();
        ch.setSound(RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM), alarm);
        ch.enableVibration(true);
        ch.setVibrationPattern(new long[] {0, 800, 400, 800});
        ch.setBypassDnd(true);
        ch.setLockscreenVisibility(Notification.VISIBILITY_PUBLIC);
        nm.createNotificationChannel(ch);

        Intent screen = new Intent(c, RingActivity.class).putExtras(about).putExtra("id", id).putExtra("at", at)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_USER_ACTION);
        PendingIntent full = PendingIntent.getActivity(c, id, screen, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        String when = when(about, System.currentTimeMillis());
        Notification n = new Notification.Builder(c, CHANNEL)
            .setSmallIcon(R.drawable.ic_alarm)
            .setContentTitle(title(about))
            .setContentText(when.isEmpty() ? clock(c, about, at) : clock(c, about, at) + " · " + when)
            .setCategory(Notification.CATEGORY_ALARM)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setOngoing(true)
            .setGroup("alarm-" + id)
            .setFullScreenIntent(full, true)
            .setContentIntent(full)
            .addAction(new Notification.Action.Builder(null, "Stop", action(c, STOP, id, about, at)).build())
            .addAction(new Notification.Action.Builder(null, "Snooze " + Look.minutes(Look.of(c).snoozeMinutes), action(c, SNOOZE, id, about, at)).build())
            .build();
        n.flags |= Notification.FLAG_INSISTENT;
        nm.notify(id, n);
    }
}
