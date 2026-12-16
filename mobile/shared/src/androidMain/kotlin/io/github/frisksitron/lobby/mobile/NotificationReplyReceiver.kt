package io.github.frisksitron.lobby.mobile

import android.app.NotificationManager
import android.app.RemoteInput
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeout

/** Handles inline reply actions directly from an Android notification without opening an SSE stream. */
class NotificationReplyReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val replyText = RemoteInput.getResultsFromIntent(intent)
            ?.getCharSequence(KEY_TEXT_REPLY)
            ?.toString()
            ?.trim()
            .orEmpty()
        val origin = intent.getStringExtra(EXTRA_ORIGIN)?.takeIf { it.isNotBlank() } ?: return
        val messageId = intent.getStringExtra(EXTRA_MESSAGE_ID)?.takeIf { it.isNotBlank() }
        val hasNotifId = intent.hasExtra(EXTRA_NOTIFICATION_ID)
        val notifId = intent.getIntExtra(EXTRA_NOTIFICATION_ID, 0)
        if (replyText.isEmpty()) return

        val pending = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            try {
                LobbyAndroid.ensureInitialized(context)
                runCatching {
                    withTimeout(8_000L) {
                        getOrCreateSharedLobbyCore().sendQuickReply(origin, messageId, replyText)
                    }
                }
            } finally {
                if (hasNotifId) {
                    context.getSystemService(NotificationManager::class.java)?.cancel(notifId)
                }
                pending.finish()
            }
        }
    }

    companion object {
        const val KEY_TEXT_REPLY = "lobby_inline_reply"
        const val EXTRA_ORIGIN = "lobby_reply_origin"
        const val EXTRA_MESSAGE_ID = "lobby_reply_message_id"
        const val EXTRA_NOTIFICATION_ID = "lobby_reply_notif_id"
    }
}
