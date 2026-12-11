package io.github.frisksitron.lobby.android

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import io.github.frisksitron.lobby.mobile.LobbyAndroid
import io.github.frisksitron.lobby.mobile.getOrCreateSharedLobbyCore
import io.github.frisksitron.lobby.mobile.showLobbyNotification

/**
 * Handles high-priority data-only wake-up payloads from `lobby-push` (FCM).
 *
 * The wake-up carries zero chat content (`lobbyInstanceId`, `kind`, optional `messageId`).
 * This service hydrates the real Message directly from the matching Lobby over HTTPS and posts
 * a native Android MessagingStyle notification with inline reply.
 */
class LobbyFirebaseMessagingService : FirebaseMessagingService() {
    override fun onNewToken(token: String) {
        LobbyAndroid.init(
            context = applicationContext,
            allowHttp = BuildConfig.DEBUG,
            pushRelayUrl = BuildConfig.PUSH_RELAY_URL,
        )
        LobbyAndroid.setPushToken(token)
    }

    override fun onMessageReceived(message: RemoteMessage) {
        LobbyAndroid.init(
            context = applicationContext,
            allowHttp = BuildConfig.DEBUG,
            pushRelayUrl = BuildConfig.PUSH_RELAY_URL,
        )
        val instanceId = message.data["lobbyInstanceId"]?.takeIf { it.isNotBlank() } ?: return
        val kind = message.data["kind"]?.takeIf { it.isNotBlank() } ?: "message"
        val messageId = message.data["messageId"]?.takeIf { it.isNotBlank() }

        val preview = runCatching {
            getOrCreateSharedLobbyCore().fetchNotificationPreview(instanceId, kind, messageId)
        }.getOrNull() ?: return

        // Suppress if the user is already actively viewing this exact Lobby in the foreground.
        if (LobbyAndroid.isForeground() && LobbyAndroid.activeLobbyOrigin() == preview.lobbyOrigin) {
            return
        }

        showLobbyNotification(
            lobbyOrigin = preview.lobbyOrigin,
            lobbyName = preview.lobbyName,
            title = preview.title,
            body = preview.body,
            kind = preview.kind,
            messageId = preview.messageId,
        )
    }
}
