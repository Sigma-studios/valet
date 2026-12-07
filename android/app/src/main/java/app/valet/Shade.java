package app.valet;

import android.app.Notification;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.service.notification.StatusBarNotification;

/**
 * valet's notifications of mail and reminders, each kind in a group with its
 * summary. Android bundles an app's ungrouped notifications once a few pile
 * up, and posts what it bundles silently: unread mail once took an alarm
 * into such a bundle, and the alarm made no sound. Grouped, they never are.
 */
final class Shade {
    /** The summary's id; its tag is the group's name. */
    private static final int SUMMARY = 1;

    private Shade() {}

    /** Shows `b` (tag `tag`) in `group`, with the group's summary: `title`, opening `page`. */
    static void post(Context c, String channel, String group, String title, int icon, String page, String tag, Notification.Builder b) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        nm.notify(tag, 0, b.setGroup(group).build());
        Intent open = new Intent(c, MainActivity.class).putExtra("page", page).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        Notification summary = new Notification.Builder(c, channel)
            .setSmallIcon(icon)
            .setContentTitle(title)
            .setGroup(group)
            .setGroupSummary(true)
            // The notifications in it make their sound; the summary none.
            .setGroupAlertBehavior(Notification.GROUP_ALERT_CHILDREN)
            .setAutoCancel(true)
            .setContentIntent(PendingIntent.getActivity(c, group.hashCode(), open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT))
            .build();
        nm.notify(group, SUMMARY, summary);
    }

    /** Removes one, and the group's summary with the last. */
    static void cancel(Context c, String tag, String group) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        nm.cancel(tag, 0);
        for (StatusBarNotification n : nm.getActiveNotifications()) {
            Notification x = n.getNotification();
            if (group.equals(x.getGroup()) && (x.flags & Notification.FLAG_GROUP_SUMMARY) == 0 && !tag.equals(n.getTag())) return;
        }
        nm.cancel(group, SUMMARY);
    }
}
