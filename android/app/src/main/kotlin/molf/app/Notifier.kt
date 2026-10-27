package molf.app

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import molf.core.AgentDot
import molf.core.AgentRow
import molf.core.NoticeRow

/// Local notifications of the agents (MB9): one per session, replaced
/// when its state moves on, taken back when the person looked. Only
/// while the app is open — there is no connection otherwise, and no
/// server in between.
///
/// Two channels (D157, D301): what waits for the person — a question, an
/// error, a program's notice — pops up and sounds; a finished turn, the
/// most frequent of them, lands in the shade quietly. Each can be moved
/// or silenced in the system's settings, which own a channel's importance
/// once it exists.
class Notifier(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)

    init {
        // Once per process: notes a process before this one left up say
        // what nobody can take back any more — its sessions' answers come
        // to this one as a list, whose dots say what still stands.
        manager?.cancelAll()
        manager?.createNotificationChannels(
            listOf(
                NotificationChannel(WAITING, context.getString(R.string.channel_waiting), NotificationManager.IMPORTANCE_HIGH),
                NotificationChannel(DONE, context.getString(R.string.channel_done), NotificationManager.IMPORTANCE_LOW),
            ),
        )
    }

    /// `hostName` is the computer's, only while the phone knows several
    /// (D157): the session's name alone does not say which one waits.
    fun show(host: String, session: ULong, name: String, hostName: String?, agent: AgentRow?, notice: NoticeRow?) {
        val allowed = ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        android.util.Log.i("molf", "notification for $name (${agent?.state ?: "notice"}), allowed=$allowed")
        if (!allowed) return
        // An agent: the event in the catalogue's words, not its own (D305)
        // — Claude Code's are a tab's status line, cut to a glance they
        // lose the question. A program: its own words, its title beside
        // them (D300).
        val status = agent?.let { context.getString(statusOf(it)) }
        val (text, programTitle) = when {
            status != null -> status to null
            notice != null -> notice.body to notice.title.ifEmpty { null }
            else -> return
        }
        val open = PendingIntent.getActivity(
            context,
            id(host, session),
            // The session itself, on its host (D149); the request code
            // keeps each notification's extras its own.
            Intent(context, MainActivity::class.java)
                .setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .putExtra(EXTRA_HOST, host)
                .putExtra(EXTRA_SESSION, session.toLong()),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val finished = agent != null && agent.state == AgentDot.DONE
        val channel = if (finished) DONE else WAITING
        // On the lock screen: what happened, not the session's name or a
        // program's words — they say what the person works on.
        val public = NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(status)
            .build()
        // One slot beside the title, the subtext: the computer's name when
        // there are several — which machine is the first thing to know —
        // else the program's title, as before. A program's title pushed
        // out of it opens the expanded text, the program's own words in the
        // program's own order; the line folded shows its body, which says
        // what it wants. Neither is a catalogue string, so joining them
        // translates nothing.
        val subText = hostName ?: programTitle
        val expanded = if (hostName != null && programTitle != null) "$programTitle\n$text" else text
        val note = NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle(name)
            .setContentText(text)
            .setSubText(subText)
            .setStyle(NotificationCompat.BigTextStyle().bigText(expanded))
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(public)
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        manager?.notify(id(host, session), note)
    }

    private fun statusOf(agent: AgentRow): Int = when (agent.state) {
        AgentDot.WAITING -> R.string.notify_waiting
        AgentDot.FAILED -> R.string.notify_failed
        else -> R.string.notify_done
    }

    fun retract(host: String, session: ULong) {
        manager?.cancel(id(host, session))
    }

    private fun id(host: String, session: ULong): Int = (host.hashCode() * 31 + session.toLong().hashCode()) and 0x7fffffff

    companion object {
        private const val WAITING = "waiting"
        private const val DONE = "done"
        const val EXTRA_HOST = "molf.host"
        const val EXTRA_SESSION = "molf.session"
    }
}
