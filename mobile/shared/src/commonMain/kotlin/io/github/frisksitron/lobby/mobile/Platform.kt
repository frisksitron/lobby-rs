package io.github.frisksitron.lobby.mobile

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.text.font.FontFamily
import coil3.ImageLoader
import io.github.frisksitron.lobby.mobile.model.LobbyMediaRequest
import kotlinx.coroutines.flow.StateFlow
import uniffi.lobby_ffi.LobbyCore
import uniffi.lobby_ffi.MobileTokenStore

expect fun lobbyFontFamily(): FontFamily

expect fun decodeImageBitmap(bytes: ByteArray): ImageBitmap?

expect fun createLobbyImageLoader(
    fetchMediaPath: (origin: String, blobId: String, preview: Boolean, fullSize: Long) -> String,
    fetchEmotePath: (sevenTvId: String) -> String,
): ImageLoader

@Composable
expect fun PlatformBackHandler(enabled: Boolean = true, onBack: () -> Unit)

@Composable
expect fun ZoomableAttachmentImage(
    request: LobbyMediaRequest,
    imageLoader: ImageLoader,
    contentDescription: String,
    modifier: Modifier = Modifier,
)

enum class HapticKind {
    CONFIRM,
    REJECT,
    TICK,
    LONG_PRESS,
    TOGGLE,
}

@Composable
expect fun rememberHaptics(): (HapticKind) -> Unit

expect fun copyTextToClipboard(label: String, text: String)

expect fun readClipboardText(): String?

expect fun openExternalUrl(url: String)

data class PickedAttachment(
    val name: String,
    val bytes: ByteArray,
)

sealed interface PickResult {
    data class Ok(val attachment: PickedAttachment) : PickResult
    data class TooLarge(val limitBytes: Long) : PickResult
    data object Unreadable : PickResult
}

@Composable
expect fun rememberPhotoPicker(
    maxBytes: Long = 0L,
    onResult: (PickResult) -> Unit,
): () -> Unit

@Composable
expect fun rememberImageOnlyPicker(
    onResult: (PickResult) -> Unit,
): () -> Unit

@Composable
expect fun rememberDocumentPicker(
    maxBytes: Long = 0L,
    onResult: (PickResult) -> Unit,
): () -> Unit

expect fun shareAttachmentFile(path: String, mimeType: String, name: String): Boolean

expect fun saveAttachmentToDownloads(path: String, mimeType: String, name: String): Boolean

expect fun showLobbyNotification(
    lobbyOrigin: String,
    lobbyName: String,
    title: String,
    body: String,
    kind: String,
    messageId: String?,
)

expect fun isAppInForeground(): Boolean

expect fun consumePendingShareText(): String?

expect fun consumePendingOpenLobbyOrigin(): String?

expect fun setActiveLobbyOrigin(origin: String?)

expect fun pushDeviceId(): String

expect fun pushRegistration(): Pair<String, String>?

expect fun observePushTokenChanges(onChanged: () -> Unit): () -> Unit

expect fun observePendingNavigation(onPending: () -> Unit): () -> Unit

expect fun getOrCreateSharedLobbyCore(): LobbyCore

expect fun platformDataDir(): String

expect fun platformAllowHttp(): Boolean

expect fun createPlatformTokenStore(): MobileTokenStore

expect fun platformName(): String

/** Registers an OS network-change listener and returns a callback to unregister it. */
expect fun observeNetworkChanges(onChanged: () -> Unit): () -> Unit

enum class AudioRouteKind {
    EARPIECE,
    SPEAKER,
    BLUETOOTH,
    HEADSET,
    OTHER,
}

data class AudioRouteOption(
    val id: String,
    val label: String,
    val kind: AudioRouteKind,
    val active: Boolean,
)

interface VoicePlatformController {
    val speakerphoneOn: StateFlow<Boolean>
    val audioRouteLabel: StateFlow<String>
    val availableRoutes: StateFlow<List<AudioRouteOption>>

    fun registerActions(onToggleMute: () -> Unit, onLeaveVoice: () -> Unit)
    fun ensureMicPermission(onGranted: () -> Unit, onDenied: () -> Unit)
    fun syncVoiceSession(
        lobbyName: String,
        active: Boolean,
        muted: Boolean,
        deafened: Boolean,
        statusText: String,
    )
    fun toggleSpeakerphone()
    fun selectAudioRoute(routeId: String)
    fun release()
}

expect fun createVoicePlatformController(): VoicePlatformController
