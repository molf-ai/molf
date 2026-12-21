package molf.app.ui

import androidx.compose.ui.platform.Clipboard

/// The text on the clipboard, for the buttons that paste a pairing link.
internal suspend fun Clipboard.text(): String? =
    getClipEntry()?.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()
