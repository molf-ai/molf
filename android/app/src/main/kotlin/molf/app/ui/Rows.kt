package molf.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import molf.core.SessionMark

/// The top strip of every screen: 64dp, the mockup's bar colour and a
/// hairline under it.
@Composable
fun TopBar(content: @Composable () -> Unit) {
    Box(
        Modifier
            .fillMaxWidth()
            .background(Ayu.bar)
            .height(56.dp),
    ) {
        Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            content()
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(Ayu.border).align(Alignment.BottomCenter))
    }
}

/// A dot, filled or a ring, in the 10dp slot at the start of a row.
@Composable
fun Dot(color: Color, hollow: Boolean, thick: Boolean) {
    Box(Modifier.width(10.dp), contentAlignment = Alignment.Center) {
        val dot = Modifier.size(8.dp)
        Box(
            if (hollow) dot.border(if (thick) 2.dp else 1.dp, color, CircleShape) else dot.background(color, CircleShape),
        )
    }
}

/// The session's mark as a dot, the core's rule (S8): waiting — or a
/// program asking — is a thick ring, a finished turn not yet seen a filled
/// dot — red when it ended in an error (D299) — working the accent,
/// anything else a thin ring.
@Composable
fun AgentDotView(mark: SessionMark?) {
    when (mark) {
        null -> Spacer(Modifier.width(10.dp))
        SessionMark.WAITING -> Dot(Ayu.orange, hollow = true, thick = true)
        SessionMark.DONE -> Dot(Ayu.green, hollow = false, thick = false)
        SessionMark.FAILED -> Dot(Ayu.red, hollow = false, thick = false)
        SessionMark.WORKING -> Dot(Ayu.accent, hollow = false, thick = false)
        SessionMark.REST -> Dot(Ayu.dim, hollow = true, thick = false)
    }
}

/// The two lines of a row: the name and, under it, the folder or the
/// address.
@Composable
fun androidx.compose.foundation.layout.RowScope.TwoLines(name: String, under: String, dim: Boolean = false) {
    androidx.compose.foundation.layout.Column(Modifier.weight(1f)) {
        Text(
            name,
            style = androidx.compose.material3.MaterialTheme.typography.bodyLarge,
            color = if (dim) Ayu.muted else Ayu.text,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(under, style = androidx.compose.material3.MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}
