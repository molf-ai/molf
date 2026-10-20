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
import molf.core.AgentNeedKind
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

    fun show(host: String, session: ULong, name: String, agent: AgentRow?, notice: NoticeRow?) {
        val allowed = ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        android.util.Log.i("molf", "notification for $name (${agent?.state ?: "notice"}), allowed=$allowed")
        if (!allowed) return
        // An agent: what it needs in the catalogue's words, its own words
        // under them (D299). A program: its own words only (D300).
        val (text, words) = when {
            agent != null -> context.getString(statusOf(agent)) to agent.message
            notice != null && notice.title.isNotEmpty() -> notice.title to notice.body
            notice != null -> notice.body to null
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
        // On the lock screen: what happened, not the agent's words or the
        // session's name — they say what the person works on.
        val public = NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(if (agent != null) text else null)
            .build()
        val note = NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle(name)
            .setContentText(words ?: text)
            .setSubText(if (words != null) text else null)
            .setStyle(words?.let { NotificationCompat.BigTextStyle().bigText(it) })
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(public)
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        manager?.notify(id(host, session), note)
    }

    private fun statusOf(agent: AgentRow): Int = when {
        agent.state == AgentDot.WAITING && agent.need == AgentNeedKind.PERMISSION -> R.string.notify_permission
        agent.state == AgentDot.WAITING && agent.need == AgentNeedKind.QUESTION -> R.string.notify_question
        agent.state == AgentDot.WAITING && agent.need == AgentNeedKind.AUTH -> R.string.notify_auth
        agent.state == AgentDot.WAITING -> R.string.notify_waiting
        agent.state == AgentDot.FAILED -> R.string.notify_failed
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
