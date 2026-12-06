package io.github.frisksitron.lobby.mobile

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.text.font.FontFamily
import coil3.ImageLoader
import io.github.frisksitron.lobby.mobile.model.LobbyMediaRequest
import kotlinx.coroutines.flow.StateFlow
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

expect fun platformDataDir(): String

expect fun createPlatformTokenStore(): MobileTokenStore

expect fun platformName(): String

/** Registers an OS network-change listener and returns a callback to unregister it. */
expect fun observeNetworkChanges(onChanged: () -> Unit): () -> Unit

interface VoicePlatformController {
    val speakerphoneOn: StateFlow<Boolean>
    val audioRouteLabel: StateFlow<String>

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
    fun release()
}

expect fun createVoicePlatformController(): VoicePlatformController
