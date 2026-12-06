package io.github.frisksitron.lobby.mobile.model

import androidx.compose.runtime.compositionLocalOf
import coil3.ImageLoader
import coil3.decode.DataSource
import coil3.decode.ImageSource
import coil3.fetch.FetchResult
import coil3.fetch.Fetcher
import coil3.fetch.SourceFetchResult
import coil3.key.Keyer
import coil3.request.Options
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okio.FileSystem
import okio.Path.Companion.toPath

/**
 * Coil 3 model for a Lobby media blob fetched through `lobby-client`'s disk `MediaCache`
 * (`Variant::Preview`, `Variant::Square`, or `Variant::Full`).
 */
data class LobbyMediaRequest(
    val origin: String,
    val blobId: String,
    val preview: Boolean,
    val fullSize: Long = 0L,
)

/** Coil 3 model for a 7TV emote fetched through `lobby-client`'s disk `EmoteCache`. */
data class LobbyEmoteRequest(
    val sevenTvId: String,
)

val LocalLobbyImageLoader = compositionLocalOf<ImageLoader?> { null }

class LobbyMediaKeyer : Keyer<LobbyMediaRequest> {
    override fun key(data: LobbyMediaRequest, options: Options): String =
        "media|${data.origin}|${data.blobId}|${data.preview}|${data.fullSize}"
}

class LobbyEmoteKeyer : Keyer<LobbyEmoteRequest> {
    override fun key(data: LobbyEmoteRequest, options: Options): String =
        "emote|${data.sevenTvId}"
}

class LobbyMediaFetcherFactory(
    private val fetchMediaPath: (origin: String, blobId: String, preview: Boolean, fullSize: Long) -> String,
) : Fetcher.Factory<LobbyMediaRequest> {
    override fun create(
        data: LobbyMediaRequest,
        options: Options,
        imageLoader: ImageLoader,
    ): Fetcher = Fetcher {
        val diskPath = withContext(Dispatchers.Default) {
            fetchMediaPath(data.origin, data.blobId, data.preview, data.fullSize)
        }
        SourceFetchResult(
            source = ImageSource(
                file = diskPath.toPath(),
                fileSystem = FileSystem.SYSTEM,
            ),
            mimeType = null,
            dataSource = DataSource.DISK,
        )
    }
}

class LobbyEmoteFetcherFactory(
    private val fetchEmotePath: (sevenTvId: String) -> String,
) : Fetcher.Factory<LobbyEmoteRequest> {
    override fun create(
        data: LobbyEmoteRequest,
        options: Options,
        imageLoader: ImageLoader,
    ): Fetcher = Fetcher {
        val diskPath = withContext(Dispatchers.Default) {
            fetchEmotePath(data.sevenTvId)
        }
        SourceFetchResult(
            source = ImageSource(
                file = diskPath.toPath(),
                fileSystem = FileSystem.SYSTEM,
            ),
            mimeType = null,
            dataSource = DataSource.DISK,
        )
    }
}
