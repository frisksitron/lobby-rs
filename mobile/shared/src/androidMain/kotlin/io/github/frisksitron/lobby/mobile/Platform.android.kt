package io.github.frisksitron.lobby.mobile

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Person
import android.app.RemoteInput
import android.graphics.drawable.Icon
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.telecom.DisconnectCause
import android.util.Base64
import android.view.HapticFeedbackConstants
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.browser.customtabs.CustomTabColorSchemeParams
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.core.content.FileProvider
import androidx.core.telecom.CallAttributesCompat
import androidx.core.telecom.CallControlScope
import androidx.core.telecom.CallEndpointCompat
import androidx.core.telecom.CallsManager
import coil3.ImageLoader
import coil3.gif.AnimatedImageDecoder
import coil3.request.crossfade
import io.github.frisksitron.lobby.mobile.model.LobbyEmoteFetcherFactory
import io.github.frisksitron.lobby.mobile.model.LobbyEmoteKeyer
import io.github.frisksitron.lobby.mobile.model.LobbyMediaFetcherFactory
import io.github.frisksitron.lobby.mobile.model.LobbyMediaKeyer
import io.github.frisksitron.lobby.mobile.model.LobbyMediaRequest
import io.github.frisksitron.lobby.shared.R
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import me.saket.telephoto.zoomable.coil3.ZoomableAsyncImage
import uniffi.lobby_ffi.FfiException
import uniffi.lobby_ffi.LobbyCore
import uniffi.lobby_ffi.MobileTokenStore
import java.io.ByteArrayOutputStream
import java.io.File
import java.security.KeyStore
import java.security.MessageDigest
import java.util.UUID
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

object LobbyAndroid {
    const val EXTRA_LOBBY_ORIGIN = "io.github.frisksitron.lobby.EXTRA_LOBBY_ORIGIN"
    private const val PREFS_PUSH = "lobby_push_prefs"
    private const val KEY_DEVICE_ID = "device_id"
    private const val KEY_PUSH_TOKEN = "fcm_token"
    private const val KEY_PUSH_RELAY_URL = "push_relay_url"
    private const val DEFAULT_PUSH_RELAY_URL = "https://push.late.fm/fcm"

    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var allowHttpInDebug: Boolean = false

    @Volatile
    private var pushRelayUrl: String = DEFAULT_PUSH_RELAY_URL

    @Volatile
    private var pushToken: String? = null

    @Volatile
    private var foreground: Boolean = true

    @Volatile
    private var activeOrigin: String? = null

    @Volatile
    private var pendingShareText: String? = null

    @Volatile
    private var pendingOpenLobbyOrigin: String? = null

    @Volatile
    private var sharedCore: LobbyCore? = null

    private val coreLock = Any()
    private val pushTokenListeners = CopyOnWriteArrayList<() -> Unit>()
    private val navigationListeners = CopyOnWriteArrayList<() -> Unit>()

    @Volatile
    private var permissionRequester: ((Array<String>, (Map<String, Boolean>) -> Unit) -> Unit)? = null

    fun init(
        context: Context,
        allowHttp: Boolean = false,
        pushRelayUrl: String = DEFAULT_PUSH_RELAY_URL,
    ) {
        val app = context.applicationContext
        appContext = app
        allowHttpInDebug = allowHttp
        val prefs = app.getSharedPreferences(PREFS_PUSH, Context.MODE_PRIVATE)
        if (pushRelayUrl.isNotBlank()) {
            this.pushRelayUrl = pushRelayUrl
            prefs.edit().putString(KEY_PUSH_RELAY_URL, pushRelayUrl).apply()
        }
        if (pushToken == null) {
            pushToken = prefs.getString(KEY_PUSH_TOKEN, null)
        }
        LobbyNativeBridge.initAndroidContext(app)
    }

    internal fun ensureInitialized(context: Context) {
        if (appContext == null) {
            val app = context.applicationContext
            val isDebug = (app.applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0
            val savedRelay = app.getSharedPreferences(PREFS_PUSH, Context.MODE_PRIVATE)
                .getString(KEY_PUSH_RELAY_URL, null)
                ?.takeIf { it.isNotBlank() }
                ?: DEFAULT_PUSH_RELAY_URL
            init(app, allowHttp = isDebug, pushRelayUrl = savedRelay)
        }
    }

    fun setForeground(isForeground: Boolean) {
        foreground = isForeground
    }

    fun setPendingShareText(text: String?) {
        pendingShareText = text
        if (!text.isNullOrBlank()) {
            navigationListeners.forEach { it() }
        }
    }

    fun setPendingOpenLobbyOrigin(origin: String?) {
        pendingOpenLobbyOrigin = origin
        if (!origin.isNullOrBlank()) {
            navigationListeners.forEach { it() }
        }
    }

    fun setPushToken(token: String) {
        val trimmed = token.trim()
        if (trimmed.isEmpty()) return
        val changed = pushToken != trimmed
        pushToken = trimmed
        appContext?.getSharedPreferences(PREFS_PUSH, Context.MODE_PRIVATE)
            ?.edit()
            ?.putString(KEY_PUSH_TOKEN, trimmed)
            ?.apply()
        if (changed) {
            pushTokenListeners.forEach { it() }
        }
    }

    fun isForeground(): Boolean = foreground
    fun activeLobbyOrigin(): String? = activeOrigin

    internal fun setActiveOrigin(origin: String?) {
        activeOrigin = origin
    }

    internal fun allowHttp(): Boolean = allowHttpInDebug

    internal fun takePendingShareText(): String? {
        val value = pendingShareText
        pendingShareText = null
        return value
    }

    internal fun takePendingOpenLobbyOrigin(): String? {
        val value = pendingOpenLobbyOrigin
        pendingOpenLobbyOrigin = null
        return value
    }

    internal fun deviceId(): String {
        val ctx = requireContext()
        val prefs = ctx.getSharedPreferences(PREFS_PUSH, Context.MODE_PRIVATE)
        val existing = prefs.getString(KEY_DEVICE_ID, null)
        if (!existing.isNullOrBlank()) return existing
        val created = "dev_${UUID.randomUUID().toString().replace("-", "")}"
        prefs.edit().putString(KEY_DEVICE_ID, created).apply()
        return created
    }

    internal fun registration(): Pair<String, String>? {
        val tok = pushToken?.takeIf { it.isNotBlank() } ?: return null
        val url = pushRelayUrl.takeIf { it.isNotBlank() } ?: return null
        return url to tok
    }

    internal fun addPushTokenListener(listener: () -> Unit): () -> Unit {
        pushTokenListeners.add(listener)
        return { pushTokenListeners.remove(listener) }
    }

    internal fun addNavigationListener(listener: () -> Unit): () -> Unit {
        navigationListeners.add(listener)
        return { navigationListeners.remove(listener) }
    }

    internal fun sharedCore(): LobbyCore {
        sharedCore?.let { return it }
        synchronized(coreLock) {
            sharedCore?.let { return it }
            val created = LobbyCore(
                dataDir = platformDataDir(),
                allowHttp = platformAllowHttp(),
                tokenStore = createPlatformTokenStore(),
            )
            sharedCore = created
            return created
        }
    }

    fun registerPermissionRequester(
        requester: ((Array<String>, (Map<String, Boolean>) -> Unit) -> Unit)?,
    ) {
        permissionRequester = requester
    }

    internal fun requireContext(): Context =
        requireNotNull(appContext) { "LobbyAndroid.init(context) must be called before LobbyApp" }

    internal fun requestPermissions(
        permissions: Array<String>,
        onResult: (Map<String, Boolean>) -> Unit,
    ) {
        val req = permissionRequester
        if (req == null) {
            onResult(permissions.associateWith { false })
        } else {
            req(permissions, onResult)
        }
    }
}

actual fun lobbyFontFamily(): FontFamily = FontFamily(
    Font(R.font.figtree_regular, FontWeight.Normal),
    Font(R.font.figtree_medium, FontWeight.Medium),
    Font(R.font.figtree_semibold, FontWeight.SemiBold),
    Font(R.font.figtree_bold, FontWeight.Bold),
)

actual fun decodeImageBitmap(bytes: ByteArray): ImageBitmap? =
    runCatching { BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap() }.getOrNull()

actual fun createLobbyImageLoader(
    fetchMediaPath: (origin: String, blobId: String, preview: Boolean, fullSize: Long) -> String,
    fetchEmotePath: (sevenTvId: String) -> String,
): ImageLoader = ImageLoader.Builder(LobbyAndroid.requireContext())
    .components {
        // minSdk is 28, so Android's native ImageDecoder handles animated WebP & GIF 7TV emotes.
        add(AnimatedImageDecoder.Factory())
        add(LobbyMediaKeyer())
        add(LobbyEmoteKeyer())
        add(LobbyMediaFetcherFactory(fetchMediaPath))
        add(LobbyEmoteFetcherFactory(fetchEmotePath))
    }
    .crossfade(120)
    .build()

@Composable
actual fun PlatformBackHandler(enabled: Boolean, onBack: () -> Unit) {
    BackHandler(enabled = enabled, onBack = onBack)
}

@Composable
actual fun ZoomableAttachmentImage(
    request: LobbyMediaRequest,
    imageLoader: ImageLoader,
    contentDescription: String,
    modifier: Modifier,
) {
    ZoomableAsyncImage(
        model = request,
        imageLoader = imageLoader,
        contentDescription = contentDescription,
        modifier = modifier,
    )
}

@Composable
actual fun rememberHaptics(): (HapticKind) -> Unit {
    val view = LocalView.current
    return remember(view) {
        { kind ->
            val constant = when (kind) {
                HapticKind.CONFIRM -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    HapticFeedbackConstants.CONFIRM
                } else {
                    HapticFeedbackConstants.KEYBOARD_TAP
                }

                HapticKind.REJECT -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    HapticFeedbackConstants.REJECT
                } else {
                    HapticFeedbackConstants.LONG_PRESS
                }

                HapticKind.TICK -> HapticFeedbackConstants.CLOCK_TICK
                HapticKind.LONG_PRESS -> HapticFeedbackConstants.LONG_PRESS
                HapticKind.TOGGLE -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                    HapticFeedbackConstants.TOGGLE_ON
                } else {
                    HapticFeedbackConstants.KEYBOARD_TAP
                }
            }
            view.performHapticFeedback(constant)
        }
    }
}

actual fun copyTextToClipboard(label: String, text: String) {
    val ctx = LobbyAndroid.requireContext()
    val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
    cm.setPrimaryClip(ClipData.newPlainText(label, text))
}

actual fun readClipboardText(): String? {
    val ctx = LobbyAndroid.requireContext()
    val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return null
    val clip = cm.primaryClip ?: return null
    if (clip.itemCount <= 0) return null
    return clip.getItemAt(0).coerceToText(ctx)?.toString()
}

actual fun openExternalUrl(url: String) {
    val ctx = LobbyAndroid.requireContext()
    val uri = runCatching { Uri.parse(url) }.getOrNull() ?: return
    val launchedCustomTab = runCatching {
        val colors = CustomTabColorSchemeParams.Builder()
            .setToolbarColor(0xFF1A1C2C.toInt())
            .setNavigationBarColor(0xFF0B0E17.toInt())
            .build()
        val intent = CustomTabsIntent.Builder()
            .setDefaultColorSchemeParams(colors)
            .setColorScheme(CustomTabsIntent.COLOR_SCHEME_DARK)
            .setShowTitle(true)
            .build()
        intent.intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        intent.launchUrl(ctx, uri)
        true
    }.getOrDefault(false)
    if (!launchedCustomTab) {
        runCatching {
            val viewIntent = Intent(Intent.ACTION_VIEW, uri).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            ctx.startActivity(viewIntent)
        }
    }
}

private const val DEFAULT_MAX_PICKED_BYTES = 10L * 1024L * 1024L
private const val BANNER_MAX_SOURCE_BYTES = 25L * 1024L * 1024L

private fun safeAttachmentName(name: String): String {
    val cleaned = name.replace(Regex("[\\\\/:*?\"<>|]"), "_").trim()
    return if (cleaned.isEmpty() || cleaned == "." || cleaned == "..") "attachment" else cleaned
}

private fun readPickedUri(context: Context, uri: Uri, maxBytes: Long): PickResult {
    val limit = if (maxBytes > 0L) maxBytes else DEFAULT_MAX_PICKED_BYTES
    return runCatching {
        var displayName: String? = null
        var reportedSize: Long? = null
        context.contentResolver.query(
            uri,
            arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
            null,
            null,
            null,
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (nameIdx >= 0) displayName = cursor.getString(nameIdx)
                val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) reportedSize = cursor.getLong(sizeIdx)
            }
        }
        if ((reportedSize ?: 0L) > limit) {
            return PickResult.TooLarge(limit)
        }
        val bytes = context.contentResolver.openInputStream(uri)?.use { input ->
            val out = ByteArrayOutputStream()
            val buf = ByteArray(16 * 1024)
            var total = 0L
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                total += n
                if (total > limit) return PickResult.TooLarge(limit)
                out.write(buf, 0, n)
            }
            out.toByteArray()
        } ?: return PickResult.Unreadable
        val fallbackExt = when (context.contentResolver.getType(uri)) {
            "image/jpeg" -> ".jpg"
            "image/png" -> ".png"
            "image/webp" -> ".webp"
            "image/gif" -> ".gif"
            "video/mp4" -> ".mp4"
            else -> ".bin"
        }
        val name = displayName?.takeIf { it.isNotBlank() } ?: "attachment$fallbackExt"
        PickResult.Ok(PickedAttachment(name = name, bytes = bytes))
    }.getOrElse { PickResult.Unreadable }
}

@Composable
actual fun rememberPhotoPicker(
    maxBytes: Long,
    onResult: (PickResult) -> Unit,
): () -> Unit {
    val scope = rememberCoroutineScope()
    val currentMax by rememberUpdatedState(maxBytes)
    val currentOnResult by rememberUpdatedState(onResult)
    val launcher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickVisualMedia(),
    ) { uri ->
        if (uri != null) {
            val ctx = LobbyAndroid.requireContext()
            val limit = currentMax
            scope.launch(Dispatchers.IO) {
                currentOnResult(readPickedUri(ctx, uri, limit))
            }
        }
    }
    return remember(launcher) {
        {
            launcher.launch(
                PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo),
            )
        }
    }
}

@Composable
actual fun rememberImageOnlyPicker(
    onResult: (PickResult) -> Unit,
): () -> Unit {
    val scope = rememberCoroutineScope()
    val currentOnResult by rememberUpdatedState(onResult)
    val launcher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickVisualMedia(),
    ) { uri ->
        if (uri != null) {
            val ctx = LobbyAndroid.requireContext()
            scope.launch(Dispatchers.IO) {
                currentOnResult(readPickedUri(ctx, uri, BANNER_MAX_SOURCE_BYTES))
            }
        }
    }
    return remember(launcher) {
        {
            launcher.launch(
                PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly),
            )
        }
    }
}

@Composable
actual fun rememberDocumentPicker(
    maxBytes: Long,
    onResult: (PickResult) -> Unit,
): () -> Unit {
    val scope = rememberCoroutineScope()
    val currentMax by rememberUpdatedState(maxBytes)
    val currentOnResult by rememberUpdatedState(onResult)
    val launcher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri != null) {
            val ctx = LobbyAndroid.requireContext()
            val limit = currentMax
            scope.launch(Dispatchers.IO) {
                currentOnResult(readPickedUri(ctx, uri, limit))
            }
        }
    }
    return remember(launcher) {
        { launcher.launch(arrayOf("*/*")) }
    }
}

actual fun shareAttachmentFile(path: String, mimeType: String, name: String): Boolean {
    val ctx = LobbyAndroid.requireContext()
    return runCatching {
        val source = File(path)
        if (!source.isFile) return false
        val shareDir = File(ctx.cacheDir, "shared_attachments").apply { mkdirs() }
        val safeName = safeAttachmentName(name)
        val staged = File(shareDir, safeName)
        source.copyTo(staged, overwrite = true)
        val uri = FileProvider.getUriForFile(ctx, "${ctx.packageName}.fileprovider", staged)
        val sendIntent = Intent(Intent.ACTION_SEND).apply {
            type = mimeType.ifBlank { "*/*" }
            putExtra(Intent.EXTRA_STREAM, uri)
            putExtra(Intent.EXTRA_TITLE, safeName)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        val chooser = Intent.createChooser(sendIntent, "Share $safeName").apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        ctx.startActivity(chooser)
        true
    }.getOrDefault(false)
}

actual fun saveAttachmentToDownloads(path: String, mimeType: String, name: String): Boolean {
    val ctx = LobbyAndroid.requireContext()
    return runCatching {
        val source = File(path)
        if (!source.isFile) return false
        val safeName = safeAttachmentName(name)
        val isImage = mimeType.startsWith("image/")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val collection = if (isImage) {
                MediaStore.Images.Media.EXTERNAL_CONTENT_URI
            } else {
                MediaStore.Downloads.EXTERNAL_CONTENT_URI
            }
            val relDir = if (isImage) {
                "${Environment.DIRECTORY_PICTURES}/Lobby"
            } else {
                "${Environment.DIRECTORY_DOWNLOADS}/Lobby"
            }
            val values = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, safeName)
                put(MediaStore.MediaColumns.MIME_TYPE, mimeType.ifBlank { "application/octet-stream" })
                put(MediaStore.MediaColumns.RELATIVE_PATH, relDir)
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }
            val destUri = ctx.contentResolver.insert(collection, values) ?: return false
            ctx.contentResolver.openOutputStream(destUri)?.use { out ->
                source.inputStream().use { it.copyTo(out) }
            } ?: return false
            values.clear()
            values.put(MediaStore.MediaColumns.IS_PENDING, 0)
            ctx.contentResolver.update(destUri, values, null, null)
            true
        } else {
            val dir = Environment.getExternalStoragePublicDirectory(
                if (isImage) Environment.DIRECTORY_PICTURES else Environment.DIRECTORY_DOWNLOADS,
            )
            val target = File(File(dir, "Lobby").apply { mkdirs() }, safeName)
            source.copyTo(target, overwrite = true)
            true
        }
    }.getOrDefault(false)
}

private val notifCounter = AtomicInteger(5000)
private const val NOTIF_DEDUP_WINDOW_MS = 30_000L
private val recentNotifications = LinkedHashMap<String, Long>()

private fun positiveNotifId(key: String): Int {
    val positive = key.hashCode() and 0x7fffffff
    return if (positive == 0) 1 else positive
}

private fun isDuplicateNotification(dedupKey: String): Boolean {
    val now = System.currentTimeMillis()
    synchronized(recentNotifications) {
        val it = recentNotifications.entries.iterator()
        while (it.hasNext()) {
            if (now - it.next().value > NOTIF_DEDUP_WINDOW_MS) it.remove()
        }
        val prev = recentNotifications[dedupKey]
        if (prev != null && now - prev <= NOTIF_DEDUP_WINDOW_MS) {
            return true
        }
        recentNotifications[dedupKey] = now
        return false
    }
}

private fun ensureNotificationChannels(manager: NotificationManager) {
    if (manager.getNotificationChannel("lobby_mentions") == null) {
        manager.createNotificationChannel(
            NotificationChannel(
                "lobby_mentions",
                "Mentions & replies",
                NotificationManager.IMPORTANCE_HIGH,
            ).apply {
                description = "Mentions (@you, @everyone) and direct replies to your Messages"
            },
        )
    }
    if (manager.getNotificationChannel("lobby_messages") == null) {
        manager.createNotificationChannel(
            NotificationChannel(
                "lobby_messages",
                "Messages",
                NotificationManager.IMPORTANCE_DEFAULT,
            ).apply {
                description = "All Messages from Lobbies where you enabled All Messages"
            },
        )
    }
    if (manager.getNotificationChannel("lobby_requests") == null) {
        manager.createNotificationChannel(
            NotificationChannel(
                "lobby_requests",
                "Ask to Join",
                NotificationManager.IMPORTANCE_HIGH,
            ).apply {
                description = "Requests from friends asking to join a Lobby"
            },
        )
    }
}

actual fun showLobbyNotification(
    lobbyOrigin: String,
    lobbyName: String,
    title: String,
    body: String,
    kind: String,
    messageId: String?,
) {
    val ctx = LobbyAndroid.requireContext()
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
        ctx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
    ) {
        return
    }
    val manager = ctx.getSystemService(NotificationManager::class.java) ?: return
    ensureNotificationChannels(manager)

    val isAccessRequest = kind == "access_request"
    val dedupKey = if (!messageId.isNullOrBlank()) {
        "$lobbyOrigin|$kind|$messageId"
    } else {
        "$lobbyOrigin|$kind|$title|$body"
    }
    if (isDuplicateNotification(dedupKey)) {
        return
    }
    val channelId = when (kind) {
        "access_request" -> "lobby_requests"
        "mention", "reply" -> "lobby_mentions"
        else -> "lobby_messages"
    }
    val notifId = when (kind) {
        "mention", "reply" -> messageId?.let { positiveNotifId("$lobbyOrigin:$it") }
            ?: notifCounter.incrementAndGet()
        "access_request" -> positiveNotifId("req:$lobbyOrigin")
        else -> positiveNotifId("msg:$lobbyOrigin")
    }

    val launchIntent = ctx.packageManager.getLaunchIntentForPackage(ctx.packageName)?.apply {
        flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        putExtra(LobbyAndroid.EXTRA_LOBBY_ORIGIN, lobbyOrigin)
    }
    val pending = launchIntent?.let {
        PendingIntent.getActivity(
            ctx,
            notifId,
            it,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }
    val builder = Notification.Builder(ctx, channelId)
        .setSmallIcon(R.drawable.ic_stat_lobby)
        .setColor(0xFF58359D.toInt())
        .setSubText(lobbyName)
        .setAutoCancel(true)
        .setCategory(Notification.CATEGORY_MESSAGE)

    if (!isAccessRequest) {
        val me = Person.Builder().setName("You").build()
        val sender = Person.Builder().setName(title).build()
        val style = Notification.MessagingStyle(me)
            .setConversationTitle(lobbyName)
            .addMessage(body, System.currentTimeMillis(), sender)
        builder.setStyle(style)

        // Inline Reply directly from the notification shade over REST (never kicks desktop session).
        val remoteInput = RemoteInput.Builder(NotificationReplyReceiver.KEY_TEXT_REPLY)
            .setLabel("Reply")
            .build()
        val replyIntent = Intent(ctx, NotificationReplyReceiver::class.java).apply {
            putExtra(NotificationReplyReceiver.EXTRA_ORIGIN, lobbyOrigin)
            putExtra(NotificationReplyReceiver.EXTRA_MESSAGE_ID, messageId)
            putExtra(NotificationReplyReceiver.EXTRA_NOTIFICATION_ID, notifId)
        }
        val replyFlags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        } else {
            PendingIntent.FLAG_UPDATE_CURRENT
        }
        val replyPending = PendingIntent.getBroadcast(ctx, notifId, replyIntent, replyFlags)
        val replyAction = Notification.Action.Builder(
            Icon.createWithResource(ctx, R.drawable.ic_stat_lobby),
            "Reply",
            replyPending,
        ).addRemoteInput(remoteInput).build()
        builder.addAction(replyAction)
    } else {
        builder.setContentTitle(title).setContentText(body)
    }
    if (pending != null) {
        builder.setContentIntent(pending)
    }
    manager.notify(notifId, builder.build())
}

actual fun isAppInForeground(): Boolean = LobbyAndroid.isForeground()

actual fun consumePendingShareText(): String? = LobbyAndroid.takePendingShareText()

actual fun consumePendingOpenLobbyOrigin(): String? = LobbyAndroid.takePendingOpenLobbyOrigin()

actual fun setActiveLobbyOrigin(origin: String?) = LobbyAndroid.setActiveOrigin(origin)

actual fun pushDeviceId(): String = LobbyAndroid.deviceId()

actual fun pushRegistration(): Pair<String, String>? = LobbyAndroid.registration()

actual fun observePushTokenChanges(onChanged: () -> Unit): () -> Unit =
    LobbyAndroid.addPushTokenListener(onChanged)

actual fun observePendingNavigation(onPending: () -> Unit): () -> Unit =
    LobbyAndroid.addNavigationListener(onPending)

actual fun getOrCreateSharedLobbyCore(): LobbyCore = LobbyAndroid.sharedCore()

actual fun platformDataDir(): String {
    val filesDir = LobbyAndroid.requireContext().filesDir
    val target = filesDir.resolve("lobby")
    val legacy = filesDir.resolve("lobby-rs")
    if (!target.exists() && legacy.exists()) {
        if (!legacy.renameTo(target)) {
            return legacy.apply { mkdirs() }.absolutePath
        }
    }
    return target.apply { mkdirs() }.absolutePath
}

actual fun platformAllowHttp(): Boolean = LobbyAndroid.allowHttp()

actual fun createPlatformTokenStore(): MobileTokenStore =
    AndroidKeystoreTokenStore(LobbyAndroid.requireContext())

actual fun platformName(): String = "Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})"

actual fun observeNetworkChanges(onChanged: () -> Unit): () -> Unit {
    val cm = LobbyAndroid.requireContext()
        .getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
        ?: return {}

    var initialized = false
    val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            if (initialized) onChanged() else initialized = true
        }

        override fun onLost(network: Network) {
            onChanged()
        }
    }

    return try {
        cm.registerDefaultNetworkCallback(callback)
        val unregister: () -> Unit = {
            runCatching { cm.unregisterNetworkCallback(callback) }
        }
        unregister
    } catch (_: Throwable) {
        {}
    }
}

actual fun createVoicePlatformController(): VoicePlatformController =
    AndroidVoiceController(LobbyAndroid.requireContext())

/**
 * Manages Android VoIP call lifecycle & audio routing via Jetpack Core Telecom (`CallsManager`),
 * falling back cleanly to `AudioManager` communication mode on devices where Telecom VoIP
 * registration is unavailable.
 */
private class AndroidVoiceController(private val context: Context) : VoicePlatformController {
    private val audioManager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val callsManager = CallsManager(context)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    private val _speakerphoneOn = MutableStateFlow(false)
    override val speakerphoneOn: StateFlow<Boolean> = _speakerphoneOn.asStateFlow()

    private val _audioRouteLabel = MutableStateFlow(detectDefaultRouteLabel())
    override val audioRouteLabel: StateFlow<String> = _audioRouteLabel.asStateFlow()

    private val _availableRoutes = MutableStateFlow<List<AudioRouteOption>>(emptyList())
    override val availableRoutes: StateFlow<List<AudioRouteOption>> = _availableRoutes.asStateFlow()

    @Volatile
    private var voiceActive = false

    @Volatile
    private var telecomRegistered = false

    @Volatile
    private var usingFallbackAudio = false

    @Volatile
    private var activeCallScope: CallControlScope? = null

    @Volatile
    private var availableEndpoints: List<CallEndpointCompat> = emptyList()

    @Volatile
    private var currentEndpoint: CallEndpointCompat? = null

    @Volatile
    private var endTelecomCall: CompletableDeferred<Unit>? = null
    private var telecomJob: Job? = null

    private var onLeaveAction: (() -> Unit)? = null
    private var focusRequest: AudioFocusRequest? = null
    private var commListener: Any? = null

    init {
        telecomRegistered = runCatching {
            callsManager.registerAppWithTelecom(CallsManager.CAPABILITY_BASELINE)
            true
        }.getOrDefault(false)
    }

    override fun registerActions(onToggleMute: () -> Unit, onLeaveVoice: () -> Unit) {
        onLeaveAction = onLeaveVoice
        VoiceForegroundService.onToggleMuteAction = onToggleMute
        VoiceForegroundService.onLeaveVoiceAction = onLeaveVoice
    }

    override fun ensureMicPermission(onGranted: () -> Unit, onDenied: () -> Unit) {
        val hasMic = context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
        val needNotif = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED

        if (hasMic && !needNotif) {
            onGranted()
            return
        }

        val toRequest = buildList {
            if (!hasMic) add(Manifest.permission.RECORD_AUDIO)
            if (needNotif) add(Manifest.permission.POST_NOTIFICATIONS)
        }.toTypedArray()

        LobbyAndroid.requestPermissions(toRequest) { results ->
            val micOk = hasMic || results[Manifest.permission.RECORD_AUDIO] == true
            if (micOk) onGranted() else onDenied()
        }
    }

    override fun syncVoiceSession(
        lobbyName: String,
        active: Boolean,
        muted: Boolean,
        deafened: Boolean,
        statusText: String,
    ) {
        if (active) {
            if (!voiceActive) {
                voiceActive = true
                startCallAudio(lobbyName.ifBlank { "Lobby Voice" })
            }
            val label = when {
                deafened -> "Deafened · $statusText"
                muted -> "Muted · $statusText"
                else -> statusText
            }
            runCatching {
                VoiceForegroundService.startOrUpdate(context, lobbyName, label, muted)
            }
        } else if (voiceActive) {
            voiceActive = false
            stopCallAudio()
            VoiceForegroundService.stop(context)
        }
    }

    override fun toggleSpeakerphone() {
        val wantSpeaker = !_speakerphoneOn.value
        _speakerphoneOn.value = wantSpeaker
        val callScope = activeCallScope
        if (callScope != null) {
            val target = pickTelecomEndpoint(wantSpeaker)
            if (target != null) {
                _audioRouteLabel.value = labelForEndpoint(target)
                scope.launch {
                    runCatching { callScope.requestEndpointChange(target) }
                }
            }
        } else if (voiceActive && usingFallbackAudio) {
            applyFallbackAudioRoute()
        } else {
            _audioRouteLabel.value = if (wantSpeaker) "Speaker" else detectDefaultRouteLabel()
        }
    }

    override fun selectAudioRoute(routeId: String) {
        val callScope = activeCallScope
        if (callScope != null) {
            val target = availableEndpoints.firstOrNull { it.identifier.toString() == routeId } ?: return
            _speakerphoneOn.value = target.type == CallEndpointCompat.TYPE_SPEAKER
            _audioRouteLabel.value = labelForEndpoint(target)
            scope.launch {
                runCatching { callScope.requestEndpointChange(target) }
            }
            publishTelecomRoutes()
            return
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val target = audioManager.availableCommunicationDevices
                .firstOrNull { it.id.toString() == routeId }
                ?: return
            runCatching { audioManager.setCommunicationDevice(target) }
            _speakerphoneOn.value = target.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
            _audioRouteLabel.value = labelForDevice(target)
            publishFallbackRoutes()
        }
    }

    override fun release() {
        onLeaveAction = null
        VoiceForegroundService.onToggleMuteAction = null
        VoiceForegroundService.onLeaveVoiceAction = null
        if (voiceActive) {
            voiceActive = false
            stopCallAudio()
            VoiceForegroundService.stop(context)
        }
        scope.cancel()
    }

    private fun startCallAudio(lobbyName: String) {
        _speakerphoneOn.value = false
        _audioRouteLabel.value = detectDefaultRouteLabel()
        if (!telecomRegistered) {
            usingFallbackAudio = true
            enterFallbackCommunicationAudio()
            return
        }
        val endSignal = CompletableDeferred<Unit>()
        endTelecomCall = endSignal
        val attrs = CallAttributesCompat(
            displayName = lobbyName,
            address = Uri.parse("lobby://voice"),
            direction = CallAttributesCompat.DIRECTION_OUTGOING,
            callType = CallAttributesCompat.CALL_TYPE_AUDIO_CALL,
        )
        telecomJob = scope.launch {
            val result = runCatching {
                callsManager.addCall(
                    callAttributes = attrs,
                    onAnswer = {},
                    onDisconnect = {
                        if (voiceActive) {
                            onLeaveAction?.invoke()
                        }
                    },
                    onSetActive = {},
                    onSetInactive = {},
                ) {
                    activeCallScope = this
                    launch { runCatching { setActive() } }
                    launch {
                        availableEndpoints.collectLatest { list ->
                            this@AndroidVoiceController.availableEndpoints = list
                            publishTelecomRoutes()
                        }
                    }
                    launch {
                        currentCallEndpoint.collectLatest { endpoint ->
                            currentEndpoint = endpoint
                            _speakerphoneOn.value = endpoint.type == CallEndpointCompat.TYPE_SPEAKER
                            _audioRouteLabel.value = labelForEndpoint(endpoint)
                            publishTelecomRoutes()
                        }
                    }
                    launch {
                        endSignal.await()
                        activeCallScope = null
                        runCatching { disconnect(DisconnectCause(DisconnectCause.LOCAL)) }
                    }
                }
            }
            if (result.isFailure && voiceActive) {
                usingFallbackAudio = true
                enterFallbackCommunicationAudio()
            }
        }
    }

    private fun publishTelecomRoutes() {
        val currentId = currentEndpoint?.identifier?.toString()
        _availableRoutes.value = availableEndpoints.map { ep ->
            AudioRouteOption(
                id = ep.identifier.toString(),
                label = labelForEndpoint(ep),
                kind = kindForEndpoint(ep),
                active = ep.identifier.toString() == currentId,
            )
        }
    }

    private fun publishFallbackRoutes() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            _availableRoutes.value = emptyList()
            return
        }
        val currentId = runCatching { audioManager.communicationDevice?.id }.getOrNull()
        _availableRoutes.value = runCatching {
            audioManager.availableCommunicationDevices.map { dev ->
                AudioRouteOption(
                    id = dev.id.toString(),
                    label = labelForDevice(dev),
                    kind = kindForDevice(dev),
                    active = dev.id == currentId,
                )
            }
        }.getOrDefault(emptyList())
    }

    private fun detectDefaultRouteLabel(): String {
        val outputs = runCatching {
            audioManager.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
        }.getOrDefault(emptyArray())
        val bt = outputs.any {
            it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO ||
                it.type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP ||
                (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
                    it.type == AudioDeviceInfo.TYPE_BLE_HEADSET)
        }
        if (bt) return "Bluetooth"
        val wired = outputs.any {
            it.type == AudioDeviceInfo.TYPE_WIRED_HEADSET ||
                it.type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES ||
                it.type == AudioDeviceInfo.TYPE_USB_HEADSET
        }
        if (wired) return "Headset"
        return "Earpiece"
    }

    private fun stopCallAudio() {
        endTelecomCall?.complete(Unit)
        endTelecomCall = null
        telecomJob = null
        activeCallScope = null
        availableEndpoints = emptyList()
        currentEndpoint = null
        _availableRoutes.value = emptyList()
        if (usingFallbackAudio) {
            usingFallbackAudio = false
            exitFallbackCommunicationAudio()
        }
    }

    private fun pickTelecomEndpoint(wantSpeaker: Boolean): CallEndpointCompat? {
        val endpoints = availableEndpoints
        if (endpoints.isEmpty()) return null
        return if (wantSpeaker) {
            endpoints.firstOrNull { it.type == CallEndpointCompat.TYPE_SPEAKER }
        } else {
            endpoints.firstOrNull { it.type == CallEndpointCompat.TYPE_BLUETOOTH }
                ?: endpoints.firstOrNull { it.type == CallEndpointCompat.TYPE_WIRED_HEADSET }
                ?: endpoints.firstOrNull { it.type == CallEndpointCompat.TYPE_EARPIECE }
        }
    }

    private fun labelForEndpoint(endpoint: CallEndpointCompat): String = when (endpoint.type) {
        CallEndpointCompat.TYPE_SPEAKER -> "Speaker"
        CallEndpointCompat.TYPE_EARPIECE -> "Earpiece"
        CallEndpointCompat.TYPE_BLUETOOTH -> "Bluetooth"
        CallEndpointCompat.TYPE_WIRED_HEADSET -> "Headset"
        CallEndpointCompat.TYPE_STREAMING -> "Stream"
        else -> endpoint.name.toString().takeIf { it.isNotBlank() } ?: "Audio"
    }

    private fun kindForEndpoint(endpoint: CallEndpointCompat): AudioRouteKind = when (endpoint.type) {
        CallEndpointCompat.TYPE_SPEAKER -> AudioRouteKind.SPEAKER
        CallEndpointCompat.TYPE_EARPIECE -> AudioRouteKind.EARPIECE
        CallEndpointCompat.TYPE_BLUETOOTH -> AudioRouteKind.BLUETOOTH
        CallEndpointCompat.TYPE_WIRED_HEADSET -> AudioRouteKind.HEADSET
        else -> AudioRouteKind.OTHER
    }

    private fun enterFallbackCommunicationAudio() {
        val attrs = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
            .build()
        val req = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(attrs)
            .setOnAudioFocusChangeListener {}
            .build()
        focusRequest = req
        runCatching { audioManager.requestAudioFocus(req) }
        runCatching { audioManager.mode = AudioManager.MODE_IN_COMMUNICATION }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val listener = AudioManager.OnCommunicationDeviceChangedListener { device ->
                if (device != null) {
                    _audioRouteLabel.value = labelForDevice(device)
                }
                publishFallbackRoutes()
            }
            commListener = listener
            runCatching {
                audioManager.addOnCommunicationDeviceChangedListener(context.mainExecutor, listener)
            }
        }
        applyFallbackAudioRoute()
        publishFallbackRoutes()
    }

    private fun applyFallbackAudioRoute() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val devices = audioManager.availableCommunicationDevices
            val target = if (_speakerphoneOn.value) {
                devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
            } else {
                devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BLE_HEADSET }
                    ?: devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO }
                    ?: devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_USB_HEADSET }
                    ?: devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_WIRED_HEADSET }
                    ?: devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES }
                    ?: devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE }
            }
            if (target != null) {
                runCatching { audioManager.setCommunicationDevice(target) }
                _audioRouteLabel.value = labelForDevice(target)
            }
        } else {
            @Suppress("DEPRECATION")
            audioManager.isSpeakerphoneOn = _speakerphoneOn.value
            _audioRouteLabel.value = if (_speakerphoneOn.value) "Speaker" else "Earpiece"
        }
    }

    private fun exitFallbackCommunicationAudio() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val listener = commListener as? AudioManager.OnCommunicationDeviceChangedListener
            commListener = null
            if (listener != null) {
                runCatching { audioManager.removeOnCommunicationDeviceChangedListener(listener) }
            }
            runCatching { audioManager.clearCommunicationDevice() }
        } else {
            @Suppress("DEPRECATION")
            audioManager.isSpeakerphoneOn = false
        }
        runCatching { audioManager.mode = AudioManager.MODE_NORMAL }
        focusRequest?.let { req ->
            runCatching { audioManager.abandonAudioFocusRequest(req) }
        }
        focusRequest = null
    }

    private fun labelForDevice(device: AudioDeviceInfo): String = when (device.type) {
        AudioDeviceInfo.TYPE_BUILTIN_SPEAKER -> "Speaker"
        AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> "Earpiece"
        AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLUETOOTH_SCO -> "Bluetooth"
        AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
        AudioDeviceInfo.TYPE_USB_HEADSET,
        -> "Headset"
        else -> device.productName?.toString()?.takeIf { it.isNotBlank() } ?: "Audio"
    }

    private fun kindForDevice(device: AudioDeviceInfo): AudioRouteKind = when (device.type) {
        AudioDeviceInfo.TYPE_BUILTIN_SPEAKER -> AudioRouteKind.SPEAKER
        AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> AudioRouteKind.EARPIECE
        AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLUETOOTH_SCO -> AudioRouteKind.BLUETOOTH
        AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
        AudioDeviceInfo.TYPE_USB_HEADSET,
        -> AudioRouteKind.HEADSET
        else -> AudioRouteKind.OTHER
    }
}

/**
 * Encrypts per-Lobby session tokens using an AES-256-GCM key held in Android Keystore and stores
 * the ciphertext in private SharedPreferences.
 */
private class AndroidKeystoreTokenStore(context: Context) : MobileTokenStore {
    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    override fun load(origin: String): String? = runLocked {
        val encoded = prefs.getString(keyFor(origin), null) ?: return@runLocked null
        val payload = Base64.decode(encoded, Base64.NO_WRAP)
        if (payload.size <= IV_BYTES) {
            throw FfiException.TokenStore("Stored token payload is truncated")
        }
        val iv = payload.copyOfRange(0, IV_BYTES)
        val ciphertext = payload.copyOfRange(IV_BYTES, payload.size)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, getOrCreateKey(), GCMParameterSpec(TAG_BITS, iv))
        String(cipher.doFinal(ciphertext), Charsets.UTF_8)
    }

    override fun save(origin: String, tokensJson: String) = runLocked {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, getOrCreateKey())
        val iv = cipher.iv
        val ciphertext = cipher.doFinal(tokensJson.toByteArray(Charsets.UTF_8))
        val payload = ByteArray(iv.size + ciphertext.size)
        System.arraycopy(iv, 0, payload, 0, iv.size)
        System.arraycopy(ciphertext, 0, payload, iv.size, ciphertext.size)
        val encoded = Base64.encodeToString(payload, Base64.NO_WRAP)
        if (!prefs.edit().putString(keyFor(origin), encoded).commit()) {
            throw FfiException.TokenStore("Failed to commit token to SharedPreferences")
        }
    }

    override fun clear(origin: String) = runLocked {
        prefs.edit().remove(keyFor(origin)).commit()
        Unit
    }

    @Synchronized
    private fun <T> runLocked(block: () -> T): T = try {
        block()
    } catch (e: FfiException) {
        throw e
    } catch (e: Throwable) {
        throw FfiException.TokenStore(e.message ?: e::class.simpleName ?: "Keystore error")
    }

    private fun getOrCreateKey(): SecretKey {
        val keyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = keyStore.getKey(KEY_ALIAS, null) as? SecretKey
        if (existing != null) return existing

        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    private fun keyFor(origin: String): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(origin.toByteArray(Charsets.UTF_8))
        return "tok_" + digest.joinToString("") { "%02x".format(it) }
    }

    private companion object {
        const val ANDROID_KEYSTORE = "AndroidKeyStore"
        const val KEY_ALIAS = "lobby_session_tokens_v1"
        const val PREFS_NAME = "lobby_tokens_encrypted"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val IV_BYTES = 12
        const val TAG_BITS = 128
    }
}
