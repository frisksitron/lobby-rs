package io.github.frisksitron.lobby.mobile.model

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.graphics.ImageBitmap
import io.github.frisksitron.lobby.mobile.decodeImageBitmap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * In-memory decoded bitmap cache backed by `lobby-client`'s disk `MediaCache`.
 * Reading `peek` inside Compose tracks per-key snapshot state so only composables showing that
 * banner recompose once its bytes arrive and decode.
 */
class BannerCache(
    private val scope: CoroutineScope,
    private val fetchBytes: (origin: String, blobId: String) -> ByteArray?,
) {
    private val bitmaps = mutableStateMapOf<String, ImageBitmap>()
    private val inflight = mutableSetOf<String>()
    private val failed = mutableSetOf<String>()

    fun peek(origin: String, blobId: String): ImageBitmap? = bitmaps[key(origin, blobId)]

    fun ensureLoaded(origin: String, blobId: String) {
        val k = key(origin, blobId)
        if (bitmaps.containsKey(k) || k in inflight || k in failed) return
        inflight.add(k)
        scope.launch(Dispatchers.Default) {
            val decoded = runCatching { fetchBytes(origin, blobId) }
                .getOrNull()
                ?.let { decodeImageBitmap(it) }
            withContext(Dispatchers.Main.immediate) {
                inflight.remove(k)
                if (decoded != null) {
                    bitmaps[k] = decoded
                } else {
                    failed.add(k)
                }
            }
        }
    }

    fun retryFailed() {
        failed.clear()
    }

    private fun key(origin: String, blobId: String): String = "$origin|$blobId"
}

val LocalBannerCache = compositionLocalOf<BannerCache?> { null }

@Composable
fun rememberBannerBitmap(origin: String, blobId: String?): ImageBitmap? {
    val cache = LocalBannerCache.current ?: return null
    if (blobId.isNullOrBlank()) return null
    val bitmap = cache.peek(origin, blobId)
    LaunchedEffect(origin, blobId, bitmap == null) {
        if (bitmap == null) {
            cache.ensureLoaded(origin, blobId)
        }
    }
    return bitmap
}
