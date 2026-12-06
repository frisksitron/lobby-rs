package io.github.frisksitron.lobby.mobile

import android.Manifest
import android.content.Context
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
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.telecom.DisconnectCause
import android.util.Base64
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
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
import uniffi.lobby_ffi.MobileTokenStore
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

object LobbyAndroid {
    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var permissionRequester: ((Array<String>, (Map<String, Boolean>) -> Unit) -> Unit)? = null

    fun init(context: Context) {
        val app = context.applicationContext
        appContext = app
        LobbyNativeBridge.initAndroidContext(app)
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

actual fun platformDataDir(): String =
    LobbyAndroid.requireContext().filesDir.resolve("lobby-rs").apply { mkdirs() }.absolutePath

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
                        }
                    }
                    launch {
                        currentCallEndpoint.collectLatest { endpoint ->
                            currentEndpoint = endpoint
                            _speakerphoneOn.value = endpoint.type == CallEndpointCompat.TYPE_SPEAKER
                            _audioRouteLabel.value = labelForEndpoint(endpoint)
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
            }
            commListener = listener
            runCatching {
                audioManager.addOnCommunicationDeviceChangedListener(context.mainExecutor, listener)
            }
        }
        applyFallbackAudioRoute()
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
