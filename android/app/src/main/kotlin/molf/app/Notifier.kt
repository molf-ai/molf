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

/// Local notifications of the agents (MB9): one per session, replaced
/// when its state moves on, taken back when the person looked. Only
/// while the app is open — there is no connection otherwise, and no
/// server in between.
class Notifier(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)

    init {
        manager?.createNotificationChannel(
            NotificationChannel(CHANNEL, context.getString(R.string.channel_agents), NotificationManager.IMPORTANCE_DEFAULT),
        )
    }

    fun show(host: String, session: ULong, name: String, agent: AgentRow) {
        val allowed = ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        android.util.Log.i("molf", "notification for $name (${agent.state}), allowed=$allowed")
        if (!allowed) return
        // What it needs in the catalogue's words; its own words under them
        // (D299), as on the desktop.
        val status = when {
            agent.state == AgentDot.WAITING && agent.need == AgentNeedKind.PERMISSION -> R.string.notify_permission
            agent.state == AgentDot.WAITING && agent.need == AgentNeedKind.QUESTION -> R.string.notify_question
            agent.state == AgentDot.WAITING && agent.need == AgentNeedKind.AUTH -> R.string.notify_auth
            agent.state == AgentDot.WAITING -> R.string.notify_waiting
            agent.state == AgentDot.FAILED -> R.string.notify_failed
            else -> R.string.notify_done
        }
        val text = context.getString(status)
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
        val note = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle(name)
            .setContentText(agent.message ?: text)
            .setSubText(text)
            .setStyle(agent.message?.let { NotificationCompat.BigTextStyle().bigText(it) })
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        manager?.notify(id(host, session), note)
    }

    fun retract(host: String, session: ULong) {
        manager?.cancel(id(host, session))
    }

    private fun id(host: String, session: ULong): Int = (host.hashCode() * 31 + session.toLong().hashCode()) and 0x7fffffff

    companion object {
        private const val CHANNEL = "agents"
        const val EXTRA_HOST = "molf.host"
        const val EXTRA_SESSION = "molf.session"
    }
}
