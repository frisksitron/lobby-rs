package io.github.frisksitron.lobby.mobile.model

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import coil3.ImageLoader
import io.github.frisksitron.lobby.mobile.AudioRouteOption
import io.github.frisksitron.lobby.mobile.PickResult
import io.github.frisksitron.lobby.mobile.PickedAttachment
import io.github.frisksitron.lobby.mobile.consumePendingOpenLobbyOrigin
import io.github.frisksitron.lobby.mobile.consumePendingShareText
import io.github.frisksitron.lobby.mobile.createLobbyImageLoader
import io.github.frisksitron.lobby.mobile.createVoicePlatformController
import io.github.frisksitron.lobby.mobile.getOrCreateSharedLobbyCore
import io.github.frisksitron.lobby.mobile.isAppInForeground
import io.github.frisksitron.lobby.mobile.observeNetworkChanges
import io.github.frisksitron.lobby.mobile.observePendingNavigation
import io.github.frisksitron.lobby.mobile.observePushTokenChanges
import io.github.frisksitron.lobby.mobile.platformName
import io.github.frisksitron.lobby.mobile.pushDeviceId
import io.github.frisksitron.lobby.mobile.pushRegistration
import io.github.frisksitron.lobby.mobile.saveAttachmentToDownloads
import io.github.frisksitron.lobby.mobile.setActiveLobbyOrigin
import io.github.frisksitron.lobby.mobile.shareAttachmentFile
import io.github.frisksitron.lobby.mobile.showLobbyNotification
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.lobby_ffi.EntryListener
import uniffi.lobby_ffi.LobbyCore
import uniffi.lobby_ffi.MobileAttachment
import uniffi.lobby_ffi.MobileCapabilities
import uniffi.lobby_ffi.MobileEntry
import uniffi.lobby_ffi.MobileEntryStep
import uniffi.lobby_ffi.MobileEntryView
import uniffi.lobby_ffi.MobileHistoryStatus
import uniffi.lobby_ffi.MobileLobby
import uniffi.lobby_ffi.MobileNoiseEngine
import uniffi.lobby_ffi.MobileNotificationLevel
import uniffi.lobby_ffi.MobilePendingMessage
import uniffi.lobby_ffi.MobilePhase
import uniffi.lobby_ffi.MobileSearchState
import uniffi.lobby_ffi.MobileSession
import uniffi.lobby_ffi.MobileSessionEvent
import uniffi.lobby_ffi.MobileSessionSnapshot
import uniffi.lobby_ffi.MobileSevenTvEmote
import uniffi.lobby_ffi.MobileSevenTvLookup
import uniffi.lobby_ffi.MobileStage
import uniffi.lobby_ffi.MobileVoicePhase
import uniffi.lobby_ffi.MobileVoiceSettings
import uniffi.lobby_ffi.MobileVoiceState
import uniffi.lobby_ffi.SessionListener

sealed interface AppScreen {
    data object Home : AppScreen
    data class Entry(val view: MobileEntryView) : AppScreen
    data class Chat(val snapshot: MobileSessionSnapshot) : AppScreen
}

data class AppUiState(
    val screen: AppScreen = AppScreen.Home,
    val clientVersion: String = "",
    val platform: String = platformName(),
    val savedLobbies: ImmutableList<MobileLobby> = persistentListOf(),
    val drafts: Map<String, String> = emptyMap(),
    val notificationLevels: Map<String, MobileNotificationLevel> = emptyMap(),
    val seenBeforeByOrigin: Map<String, String?> = emptyMap(),
    val voiceSettings: MobileVoiceSettings = MobileVoiceSettings(
        noiseSuppression = true,
        noiseEngine = MobileNoiseEngine.STANDARD,
        echoCancellation = false,
        compressor = true,
        compressorAmount = 50u,
    ),
    val sevenTvResults: List<MobileSevenTvEmote> = emptyList(),
    val sevenTvLoading: Boolean = false,
    val sevenTvError: String? = null,
    val sevenTvSetName: String? = null,
    val bannerError: String? = null,
    val voiceNotice: String? = null,
)

class LobbyAppModel : ViewModel() {
    private val core: LobbyCore = getOrCreateSharedLobbyCore()

    private val voicePlatform = createVoicePlatformController()
    val speakerphoneOn: StateFlow<Boolean> = voicePlatform.speakerphoneOn
    val audioRouteLabel: StateFlow<String> = voicePlatform.audioRouteLabel
    val availableAudioRoutes: StateFlow<List<AudioRouteOption>> = voicePlatform.availableRoutes

    private val _toasts = MutableSharedFlow<String>(extraBufferCapacity = 8)
    val toasts: SharedFlow<String> = _toasts.asSharedFlow()

    val banners: BannerCache = BannerCache(viewModelScope) { origin, blobId ->
        runCatching { core.fetchMediaBytes(origin, blobId, preview = false) }.getOrNull()
    }

    val imageLoader: ImageLoader = createLobbyImageLoader(
        fetchMediaPath = { origin, blobId, preview, fullSize ->
            core.fetchMediaPath(origin, blobId, preview, fullSize.toULong())
        },
        fetchEmotePath = { sevenTvId ->
            core.fetchEmotePath(sevenTvId)
        },
    )

    private var activeEntry: MobileEntry? = null
    private var activeSession: MobileSession? = null
    private val lastSnapshots = mutableMapOf<String, MobileSessionSnapshot>()
    private val preConnectSends = mutableMapOf<String, MutableList<Pair<String, String?>>>()
    private var optimisticNonceCounter = 0L
    private var lastTypingSentMs = 0L

    @Volatile
    private var entryGen: Long = 0L

    @Volatile
    private var sessionGen: Long = 0L

    @Volatile
    private var pushSyncedSessionGen: Long = -1L
    private val stopNetworkMonitor: () -> Unit
    private val stopPushTokenMonitor: () -> Unit
    private val stopNavigationMonitor: () -> Unit

    private val initialSavedLobbies = core.savedLobbies().toImmutableList()
    private val initialLastOrigin = core.lastActiveOrigin()
    private val initialNotificationLevels: Map<String, MobileNotificationLevel> = initialSavedLobbies
        .associate { lobby ->
            lobby.origin to runCatching { core.notificationLevel(lobby.origin) }
                .getOrDefault(MobileNotificationLevel.MENTIONS)
        }
    private val initialScreen: AppScreen = initialLastOrigin?.let { origin ->
        val saved = initialSavedLobbies.firstOrNull { it.origin == origin }
        if (saved != null) AppScreen.Chat(seedSnapshot(origin, saved)) else AppScreen.Home
    } ?: AppScreen.Home

    private val initialDrafts: Map<String, String> = initialSavedLobbies
        .mapNotNull { lobby ->
            val draft = runCatching { core.unsentDraft(lobby.origin) }.getOrDefault("")
            if (draft.isNotEmpty()) lobby.origin to draft else null
        }
        .toMap()

    private val initialVoiceSettings: MobileVoiceSettings = runCatching { core.voiceSettings() }
        .getOrDefault(
            MobileVoiceSettings(
                noiseSuppression = true,
                noiseEngine = MobileNoiseEngine.STANDARD,
                echoCancellation = false,
                compressor = true,
                compressorAmount = 50u,
            ),
        )

    private val _state = MutableStateFlow(
        AppUiState(
            screen = initialScreen,
            clientVersion = core.clientVersion(),
            savedLobbies = initialSavedLobbies,
            drafts = initialDrafts,
            notificationLevels = initialNotificationLevels,
            voiceSettings = initialVoiceSettings,
        ),
    )
    val state: StateFlow<AppUiState> = _state.asStateFlow()

    private val _startupReady = MutableStateFlow(false)
    val startupReady: StateFlow<Boolean> = _startupReady.asStateFlow()

    init {
        voicePlatform.registerActions(
            onToggleMute = { toggleMute() },
            onLeaveVoice = { leaveVoice() },
        )
        stopNetworkMonitor = observeNetworkChanges {
            banners.retryFailed()
            activeSession?.probeNow()
        }
        stopPushTokenMonitor = observePushTokenChanges {
            syncAllPushSubscriptions()
        }
        stopNavigationMonitor = observePendingNavigation {
            consumePendingNavigation()
        }
        val deepLinkOrigin = consumePendingOpenLobbyOrigin()
        if (deepLinkOrigin != null) {
            openSavedLobby(deepLinkOrigin)
            scheduleStartupSplashTimeout()
        } else if (initialLastOrigin != null && initialScreen is AppScreen.Chat) {
            autoResumeIfAvailable()
            scheduleStartupSplashTimeout()
        } else {
            _startupReady.value = true
        }
        ingestPendingShareIfAny()
        syncAllPushSubscriptions()
    }

    private fun scheduleStartupSplashTimeout() {
        viewModelScope.launch {
            delay(STARTUP_SPLASH_MAX_MS)
            _startupReady.value = true
        }
    }

    private fun markStartupReadyIfPopulated(snapshot: MobileSessionSnapshot) {
        if (!_startupReady.value && (snapshot.messages.isNotEmpty() || snapshot.phase != MobilePhase.CONNECTING)) {
            _startupReady.value = true
        }
    }

    fun emitToast(message: String) {
        _toasts.tryEmit(message)
    }

    fun ingestPendingShareIfAny() {
        val shared = consumePendingShareText()?.trim().orEmpty()
        if (shared.isEmpty()) return
        val origin = (_state.value.screen as? AppScreen.Chat)?.snapshot?.origin
            ?: initialLastOrigin
            ?: _state.value.savedLobbies.firstOrNull()?.origin
            ?: return
        val existing = _state.value.drafts[origin].orEmpty()
        val combined = if (existing.isBlank()) shared else "$existing\n$shared"
        updateDraft(origin, combined)
        emitToast("Added shared text to composer")
    }

    private fun autoResumeIfAvailable() {
        val last = initialLastOrigin ?: return
        val myGen = ++sessionGen
        viewModelScope.launch(Dispatchers.Default) {
            val hasTokens = runCatching { core.hasSession(last) }.getOrDefault(false)
            if (myGen != sessionGen) return@launch
            if (hasTokens) {
                openSessionInternal(last)
            } else {
                _state.update {
                    if (it.screen is AppScreen.Chat && it.screen.snapshot.origin == last) {
                        it.copy(screen = AppScreen.Home)
                    } else {
                        it
                    }
                }
                _startupReady.value = true
            }
        }
    }

    fun onAppForegrounded() {
        activeEntry?.windowActive()
        activeSession?.probeNow()
    }

    fun startEntry(prefillAddress: String? = null) {
        closeSessionAsync()
        val myEntryGen = ++entryGen
        activeEntry = null
        val entry = core.startEntry(
            object : EntryListener {
                override fun onUpdate(view: MobileEntryView) {
                    if (myEntryGen != entryGen) return
                    val signedInOrigin = view.origin
                    if (view.step is MobileEntryStep.SignedIn && signedInOrigin != null) {
                        viewModelScope.launch(Dispatchers.Default) {
                            if (myEntryGen != entryGen) return@launch
                            activeEntry = null
                            openSessionInternal(signedInOrigin)
                        }
                    } else {
                        _state.update {
                            it.copy(
                                screen = AppScreen.Entry(view),
                                savedLobbies = core.savedLobbies().toImmutableList(),
                            )
                        }
                    }
                }
            },
        )
        activeEntry = entry
        _state.update { it.copy(screen = AppScreen.Entry(entry.currentView()), bannerError = null) }
        if (!prefillAddress.isNullOrBlank()) {
            entry.connectAddress(prefillAddress)
        }
    }

    fun openSavedLobby(origin: String) {
        val saved = _state.value.savedLobbies.firstOrNull { it.origin == origin }
        val myGen = ++sessionGen
        _state.update {
            it.copy(
                screen = AppScreen.Chat(seedSnapshot(origin, saved)),
                bannerError = null,
                voiceNotice = null,
            )
        }
        viewModelScope.launch(Dispatchers.Default) {
            val hasTokens = runCatching { core.hasSession(origin) }.getOrDefault(false)
            if (myGen != sessionGen) return@launch
            if (hasTokens) {
                openSessionInternal(origin)
            } else {
                startEntry(prefillAddress = origin)
            }
        }
    }

    fun removeSavedLobby(origin: String) {
        val pushEnabled = _state.value.savedLobbies
            .firstOrNull { it.origin == origin }
            ?.capabilities
            ?.push == true
        val deviceId = pushDeviceId()
        lastSnapshots.remove(origin)
        _state.update {
            it.copy(
                savedLobbies = it.savedLobbies.filterNot { lobby -> lobby.origin == origin }.toImmutableList(),
                drafts = it.drafts - origin,
            )
        }
        viewModelScope.launch(Dispatchers.Default) {
            if (pushEnabled) {
                runCatching { core.unregisterPushSubscription(origin, deviceId) }
            }
            runCatching { core.removeSavedLobby(origin) }
            _state.update { it.copy(savedLobbies = core.savedLobbies().toImmutableList()) }
        }
        emitToast("Removed Lobby from device")
    }

    fun cancelEntry() {
        entryGen++
        activeEntry = null
        _state.update {
            it.copy(
                screen = AppScreen.Home,
                savedLobbies = core.savedLobbies().toImmutableList(),
            )
        }
    }

    fun entryConnect(address: String) = activeEntry?.connectAddress(address)
    fun entryEdited() = activeEntry?.edited()
    fun entrySendCode(email: String) = activeEntry?.sendCode(email)
    fun entryResendCode() = activeEntry?.resendCode()
    fun entrySubmitCode(code: String) = activeEntry?.submitCode(code)
    fun entryPickName(name: String) = activeEntry?.pickName(name)
    fun entryCheckNow() = activeEntry?.checkNow()
    fun entryGoTo(stage: MobileStage) = activeEntry?.goTo(stage)
    fun entryBack() = activeEntry?.back()

    fun updateDraft(origin: String, text: String) {
        _state.update {
            val next = if (text.isEmpty()) it.drafts - origin else it.drafts + (origin to text)
            it.copy(drafts = next)
        }
        if (text.isNotBlank()) {
            val now = System.currentTimeMillis()
            if (now - lastTypingSentMs >= 3000L) {
                lastTypingSentMs = now
                activeSession?.notifyTyping()
            }
        }
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { core.saveUnsentDraft(origin, text) }
        }
    }

    fun sendMessage(text: String, replyToMessageId: String? = null) {
        val trimmed = text.trim()
        val snap = (_state.value.screen as? AppScreen.Chat)?.snapshot
        val hasReadyAttachments = snap?.draftAttachments?.isNotEmpty() == true
        if (trimmed.isEmpty() && !hasReadyAttachments) return
        val session = activeSession
        val currentOrigin = snap?.origin
        if (currentOrigin != null) {
            updateDraft(currentOrigin, "")
        }
        if (trimmed.isNotEmpty()) {
            mutateCurrentChatSnapshot { current ->
                val nonce = "__opt_${++optimisticNonceCounter}"
                val queued = current.phase != MobilePhase.CONNECTED
                current.copy(
                    pendingMessages = current.pendingMessages + MobilePendingMessage(
                        nonce = nonce,
                        content = trimmed,
                        queued = queued,
                        replyToId = replyToMessageId,
                        replyAuthor = replyToMessageId?.let { id ->
                            current.messages.firstOrNull { it.id == id }?.authorName
                        },
                        replyPreview = replyToMessageId?.let { id ->
                            current.messages.firstOrNull { it.id == id }?.content
                        },
                        attachments = emptyList(),
                    ),
                )
            }
        }
        if (session != null) {
            if (replyToMessageId != null) {
                session.replyMessage(replyToMessageId, trimmed)
            } else {
                session.sendMessage(trimmed)
            }
        } else if (currentOrigin != null && trimmed.isNotEmpty()) {
            synchronized(preConnectSends) {
                preConnectSends.getOrPut(currentOrigin) { mutableListOf() }.add(trimmed to replyToMessageId)
            }
        }
    }

    fun editMessage(messageId: String, content: String) {
        val trimmed = content.trim()
        if (trimmed.isEmpty()) return
        activeSession?.editMessage(messageId, trimmed)
    }

    fun deleteMessage(messageId: String) {
        activeSession?.deleteMessage(messageId)
    }

    fun toggleReaction(messageId: String, emoji: String, currentlyReacted: Boolean) {
        activeSession?.setReaction(messageId, emoji, !currentlyReacted)
    }

    fun handlePickedAttachment(result: PickResult) {
        when (result) {
            is PickResult.Ok -> attachFile(result.attachment)
            is PickResult.TooLarge -> {
                activeSession?.reportAttachTooLarge()
                val mb = (result.limitBytes / (1024L * 1024L)).coerceAtLeast(1L)
                emitToast("File is larger than the ${mb} MB Lobby limit")
            }
            PickResult.Unreadable -> {
                activeSession?.reportAttachUnreadable()
                emitToast("Could not read that file")
            }
        }
    }

    fun attachFile(picked: PickedAttachment) {
        val session = activeSession ?: return
        viewModelScope.launch(Dispatchers.Default) {
            session.attachBytes(picked.name, picked.bytes)
        }
    }

    fun retryAttachment(draftId: String) {
        activeSession?.retryAttachment(draftId)
    }

    fun removeAttachment(draftId: String) {
        activeSession?.removeAttachment(draftId)
    }

    fun searchMessages(query: String) {
        activeSession?.search(query)
    }

    fun searchMoreMessages() {
        activeSession?.searchMore()
    }

    fun clearSearch() {
        activeSession?.clearSearch()
    }

    fun setDnd(dnd: Boolean) {
        mutateCurrentChatSnapshot { it.copy(meDnd = dnd) }
        activeSession?.setDnd(dnd)
    }

    fun setNotificationLevel(origin: String, level: MobileNotificationLevel) {
        _state.update { it.copy(notificationLevels = it.notificationLevels + (origin to level)) }
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { core.setNotificationLevel(origin, level) }
            if (lobbySupportsPush(origin)) {
                syncPushForLobby(origin)
            }
        }
    }

    fun updateVoiceSettings(next: MobileVoiceSettings) {
        _state.update { it.copy(voiceSettings = next) }
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { core.setVoiceSettings(next) }
        }
    }

    fun setMemberVolume(userId: String, percent: Int) {
        val clamped = percent.coerceIn(0, 200).toUShort()
        mutateCurrentChatSnapshot { snap ->
            snap.copy(
                members = snap.members.map { m ->
                    if (m.id == userId) m.copy(volumePercent = clamped) else m
                },
            )
        }
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { activeSession?.setMemberVolume(userId, clamped) }
        }
    }

    fun markSeen(origin: String, messageId: String) {
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { core.markSeen(origin, messageId) }
        }
    }

    fun clearSeenDivider(origin: String) {
        _state.update { it.copy(seenBeforeByOrigin = it.seenBeforeByOrigin - origin) }
    }

    fun uploadProfileBanner(bytes: ByteArray, zoom: Float = 1f, panX: Float = 0f, panY: Float = 0f) {
        val session = activeSession ?: return
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { session.setAvatarBytes(bytes, zoom, panX, panY) }
                .onSuccess { emitToast("Profile banner updated") }
                .onFailure { err -> emitToast(err.message ?: "Could not update profile banner") }
        }
    }

    fun removeProfileBanner() {
        activeSession?.removeAvatar()
        emitToast("Profile banner removed")
    }

    fun uploadLobbyBanner(bytes: ByteArray, zoom: Float = 1f, panX: Float = 0f, panY: Float = 0f) {
        val session = activeSession ?: return
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { session.setIconBytes(bytes, zoom, panX, panY) }
                .onSuccess { emitToast("Lobby banner updated") }
                .onFailure { err -> emitToast(err.message ?: "Could not update Lobby banner") }
        }
    }

    fun removeLobbyBanner() {
        activeSession?.removeIcon()
        emitToast("Lobby banner removed")
    }

    fun makeOwner(userId: String) {
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { activeSession?.makeOwner(userId) }
                .onFailure { err -> emitToast(err.message ?: "Could not transfer ownership") }
        }
    }

    fun removeMember(userId: String) {
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { activeSession?.removeMember(userId) }
                .onFailure { err -> emitToast(err.message ?: "Could not remove Member") }
        }
    }

    fun handOverAndLeave(userId: String) {
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { activeSession?.handOverAndLeave(userId) }
                .onFailure { err -> emitToast(err.message ?: "Could not hand over ownership") }
        }
    }

    fun searchSevenTv(query: String) {
        val snap = (_state.value.screen as? AppScreen.Chat)?.snapshot
        if (snap == null || !snap.capabilities.emotes7tv) return
        val trimmed = query.trim()
        _state.update {
            it.copy(
                sevenTvLoading = true,
                sevenTvError = null,
                sevenTvSetName = null,
            )
        }
        viewModelScope.launch(Dispatchers.Default) {
            val isLink = trimmed.startsWith("http://") ||
                trimmed.startsWith("https://") ||
                trimmed.equals("global", ignoreCase = true)
            if (isLink) {
                runCatching { core.lookupSevenTv(trimmed) }
                    .onSuccess { found ->
                        when (found) {
                            is MobileSevenTvLookup.Emote -> _state.update {
                                it.copy(
                                    sevenTvResults = listOf(found.emote),
                                    sevenTvLoading = false,
                                    sevenTvError = null,
                                    sevenTvSetName = null,
                                )
                            }
                            is MobileSevenTvLookup.Set -> _state.update {
                                it.copy(
                                    sevenTvResults = found.emotes,
                                    sevenTvLoading = false,
                                    sevenTvError = null,
                                    sevenTvSetName = found.name,
                                )
                            }
                        }
                    }
                    .onFailure { err ->
                        _state.update {
                            it.copy(
                                sevenTvLoading = false,
                                sevenTvError = err.message ?: "Could not reach 7TV",
                            )
                        }
                    }
            } else {
                runCatching { core.searchSevenTv(trimmed, 30u) }
                    .onSuccess { items ->
                        _state.update {
                            it.copy(
                                sevenTvResults = items,
                                sevenTvLoading = false,
                                sevenTvError = null,
                                sevenTvSetName = null,
                            )
                        }
                    }
                    .onFailure { err ->
                        _state.update {
                            it.copy(
                                sevenTvLoading = false,
                                sevenTvError = err.message ?: "Could not reach 7TV",
                            )
                        }
                    }
            }
        }
    }

    fun addSevenTvEmote(emote: MobileSevenTvEmote, customName: String? = null) {
        val snap = (_state.value.screen as? AppScreen.Chat)?.snapshot
        if (snap == null || !snap.capabilities.emotes7tv) return
        val name = (customName?.trim()?.takeIf { it.isNotEmpty() } ?: emote.sanitizedName ?: emote.name).trim()
        viewModelScope.launch(Dispatchers.Default) {
            runCatching {
                activeSession?.addEmote(
                    name = name,
                    sevenTvId = emote.sevenTvId,
                    width = emote.width,
                    height = emote.height,
                    animated = emote.animated,
                )
            }
                .onSuccess { emitToast("Added :$name:") }
                .onFailure { err -> emitToast(err.message ?: "Could not add emote") }
        }
    }

    fun removeEmote(name: String) {
        val snap = (_state.value.screen as? AppScreen.Chat)?.snapshot
        if (snap == null || !snap.capabilities.emotes7tv) return
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { activeSession?.removeEmote(name) }
                .onSuccess { emitToast("Removed :$name:") }
                .onFailure { err -> emitToast(err.message ?: "Could not remove emote") }
        }
    }

    fun consumePendingNavigation() {
        val openOrigin = consumePendingOpenLobbyOrigin()
        if (!openOrigin.isNullOrBlank()) {
            val currentOrigin = (_state.value.screen as? AppScreen.Chat)?.snapshot?.origin
            if (currentOrigin != openOrigin) {
                openSavedLobby(openOrigin)
            }
        }
        ingestPendingShareIfAny()
    }

    private fun lobbySupportsPush(origin: String): Boolean {
        val active = (_state.value.screen as? AppScreen.Chat)?.snapshot
        if (active != null && active.origin == origin) {
            return active.capabilities.push
        }
        return _state.value.savedLobbies
            .firstOrNull { it.origin == origin }
            ?.capabilities
            ?.push == true
    }

    private fun syncPushForLobby(origin: String) {
        val (endpoint, token) = pushRegistration() ?: return
        val deviceId = pushDeviceId()
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { core.syncPushSubscription(origin, deviceId, endpoint, token) }
        }
    }

    private fun syncAllPushSubscriptions() {
        val (endpoint, token) = pushRegistration() ?: return
        val deviceId = pushDeviceId()
        viewModelScope.launch(Dispatchers.Default) {
            val lobbies = runCatching { core.savedLobbies() }.getOrDefault(emptyList())
            lobbies.forEach { lobby ->
                if (!lobby.capabilities.push) return@forEach
                val hasTokens = runCatching { core.hasSession(lobby.origin) }.getOrDefault(false)
                if (hasTokens) {
                    runCatching { core.syncPushSubscription(lobby.origin, deviceId, endpoint, token) }
                }
            }
        }
    }

    fun renameMe(newName: String) {
        val session = activeSession ?: return
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { session.rename(newName.trim()) }
                .onFailure { err ->
                    emitToast(err.message ?: "Could not change name")
                }
        }
    }

    fun leaveLobby() {
        activeSession?.leaveLobby()
    }

    fun shareAttachment(origin: String, attachment: MobileAttachment) {
        viewModelScope.launch(Dispatchers.Default) {
            val ok = runCatching {
                val path = core.fetchMediaPath(origin, attachment.id, preview = false, fullSize = attachment.size)
                shareAttachmentFile(path, attachment.mimeType, attachment.name)
            }.getOrDefault(false)
            if (!ok) {
                emitToast("Could not share ${attachment.name}")
            }
        }
    }

    fun saveAttachment(origin: String, attachment: MobileAttachment) {
        viewModelScope.launch(Dispatchers.Default) {
            val ok = runCatching {
                val path = core.fetchMediaPath(origin, attachment.id, preview = false, fullSize = attachment.size)
                saveAttachmentToDownloads(path, attachment.mimeType, attachment.name)
            }.getOrDefault(false)
            emitToast(if (ok) "Saved ${attachment.name}" else "Could not save ${attachment.name}")
        }
    }

    fun loadOlderMessages() {
        mutateCurrentChatSnapshot { snap ->
            if (snap.hasOlder && !snap.loadingOlder) snap.copy(loadingOlder = true) else snap
        }
        activeSession?.loadOlder()
    }

    fun retryConnection() {
        banners.retryFailed()
        mutateCurrentChatSnapshot { snap ->
            if (snap.phase != MobilePhase.CONNECTED) {
                snap.copy(phase = MobilePhase.CONNECTING, phaseDetail = "Connecting…")
            } else {
                snap
            }
        }
        activeSession?.retryNow()
    }

    fun joinVoice() {
        val session = activeSession ?: return
        val snap = (_state.value.screen as? AppScreen.Chat)?.snapshot ?: return
        if (!snap.capabilities.voice) return
        val lobbyName = snap.lobbyName ?: "Lobby"
        _state.update { it.copy(voiceNotice = null) }
        voicePlatform.ensureMicPermission(
            onGranted = {
                mutateCurrentChatSnapshot { snap ->
                    snap.copy(
                        inVoice = true,
                        voice = snap.voice.copy(phase = MobileVoicePhase.JOINING),
                        members = snap.members.map { m ->
                            if (m.id == snap.meId) {
                                m.copy(
                                    inVoice = true,
                                    muted = false,
                                    deafened = false,
                                    speaking = false,
                                )
                            } else {
                                m
                            }
                        },
                    )
                }
                voicePlatform.syncVoiceSession(
                    lobbyName = lobbyName,
                    active = true,
                    muted = false,
                    deafened = false,
                    statusText = "Joining Voice…",
                )
                session.joinVoice()
            },
            onDenied = {
                _state.update {
                    it.copy(voiceNotice = "Microphone permission is required to join Voice.")
                }
            },
        )
    }

    fun leaveVoice() {
        mutateCurrentChatSnapshot { snap ->
            snap.copy(
                inVoice = false,
                voice = idleVoiceState(),
                members = snap.members.map { m ->
                    if (m.id == snap.meId) {
                        m.copy(inVoice = false, muted = false, deafened = false, speaking = false)
                    } else {
                        m
                    }
                },
            )
        }
        activeSession?.leaveVoice()
        stopVoicePlatform()
    }

    fun toggleMute() {
        val voice = (_state.value.screen as? AppScreen.Chat)?.snapshot?.voice ?: return
        if (voice.phase == MobileVoicePhase.IDLE || voice.phase == MobileVoicePhase.JOINING) return
        mutateCurrentChatSnapshot { snap ->
            val nextMuted = !snap.voice.muted
            val nextDeafened = if (!nextMuted) false else snap.voice.deafened
            snap.copy(
                voice = snap.voice.copy(muted = nextMuted, deafened = nextDeafened),
                members = snap.members.map { m ->
                    if (m.id == snap.meId) {
                        m.copy(
                            muted = nextMuted,
                            deafened = nextDeafened,
                            speaking = if (nextMuted) false else m.speaking,
                        )
                    } else {
                        m
                    }
                },
            )
        }
        activeSession?.toggleMute()
    }

    fun toggleDeafen() {
        val voice = (_state.value.screen as? AppScreen.Chat)?.snapshot?.voice ?: return
        if (voice.phase == MobileVoicePhase.IDLE || voice.phase == MobileVoicePhase.JOINING) return
        mutateCurrentChatSnapshot { snap ->
            val nextDeafened = !snap.voice.deafened
            val nextMuted = if (nextDeafened) true else snap.voice.muted
            snap.copy(
                voice = snap.voice.copy(muted = nextMuted, deafened = nextDeafened),
                members = snap.members.map { m ->
                    if (m.id == snap.meId) {
                        m.copy(
                            muted = nextMuted,
                            deafened = nextDeafened,
                            speaking = if (nextMuted) false else m.speaking,
                        )
                    } else {
                        m
                    }
                },
            )
        }
        activeSession?.toggleDeafen()
    }

    fun toggleSpeakerphone() {
        voicePlatform.toggleSpeakerphone()
    }

    fun selectAudioRoute(routeId: String) {
        voicePlatform.selectAudioRoute(routeId)
    }

    fun dismissVoiceNotice() {
        _state.update { it.copy(voiceNotice = null) }
    }

    fun vouch(requestId: String) {
        mutateCurrentChatSnapshot { snap ->
            snap.copy(accessRequests = snap.accessRequests.filterNot { it.id == requestId })
        }
        activeSession?.vouch(requestId)
        emitToast("Vouched Member into the Lobby")
    }

    fun decline(requestId: String) {
        mutateCurrentChatSnapshot { snap ->
            snap.copy(accessRequests = snap.accessRequests.filterNot { it.id == requestId })
        }
        activeSession?.decline(requestId)
        emitToast("Declined request")
    }

    fun signOut() {
        sessionGen++
        stopVoicePlatform()
        setActiveLobbyOrigin(null)
        val session = activeSession ?: return
        val origin = session.origin()
        val pushEnabled = lobbySupportsPush(origin)
        val deviceId = pushDeviceId()
        lastSnapshots.remove(origin)
        activeSession = null
        _state.update {
            it.copy(
                screen = AppScreen.Home,
                savedLobbies = core.savedLobbies().toImmutableList(),
                voiceNotice = null,
            )
        }
        viewModelScope.launch(Dispatchers.Default) {
            if (pushEnabled) {
                runCatching { core.unregisterPushSubscription(origin, deviceId) }
            }
            runCatching { session.signOut() }
            _state.update { it.copy(savedLobbies = core.savedLobbies().toImmutableList()) }
        }
    }

    fun backToLobbies() {
        setActiveLobbyOrigin(null)
        closeSessionAsync()
        _state.update {
            it.copy(
                screen = AppScreen.Home,
                savedLobbies = core.savedLobbies().toImmutableList(),
                voiceNotice = null,
            )
        }
    }

    private fun openSessionInternal(origin: String) {
        entryGen++
        val mySessionGen = ++sessionGen
        setActiveLobbyOrigin(origin)
        stopVoicePlatform()
        activeSession?.let { old -> runCatching { old.disconnect() } }
        activeSession = null
        val savedLevel = runCatching { core.notificationLevel(origin) }
            .getOrDefault(MobileNotificationLevel.MENTIONS)
        val seenBefore = runCatching { core.seenMessageId(origin) }.getOrNull()
        _state.update {
            it.copy(
                notificationLevels = it.notificationLevels + (origin to savedLevel),
                seenBeforeByOrigin = it.seenBeforeByOrigin + (origin to seenBefore),
            )
        }
        runCatching {
            core.connectLobby(
                origin = origin,
                listener = object : SessionListener {
                    override fun onUpdate(snapshot: MobileSessionSnapshot) {
                        if (mySessionGen != sessionGen) return
                        cacheSnapshot(snapshot)
                        syncVoiceFromSnapshot(snapshot)
                        if (snapshot.phase == MobilePhase.CONNECTED &&
                            snapshot.capabilities.push &&
                            pushSyncedSessionGen != mySessionGen
                        ) {
                            pushSyncedSessionGen = mySessionGen
                            syncPushForLobby(origin)
                        }
                        _state.update {
                            it.copy(
                                screen = AppScreen.Chat(snapshot),
                                savedLobbies = core.savedLobbies().toImmutableList(),
                            )
                        }
                        markStartupReadyIfPopulated(snapshot)
                    }

                    override fun onEvent(event: MobileSessionEvent) {
                        if (mySessionGen != sessionGen) return
                        handleSessionEvent(origin, event)
                    }
                },
            )
        }.onSuccess { session ->
            if (mySessionGen != sessionGen) {
                runCatching { session.disconnect() }
                return
            }
            activeSession = session
            val queued = synchronized(preConnectSends) { preConnectSends.remove(origin).orEmpty() }
            queued.forEach { (text, replyTo) ->
                if (replyTo != null) {
                    session.replyMessage(replyTo, text)
                } else {
                    session.sendMessage(text)
                }
            }
            val snap = session.currentSnapshot()
            cacheSnapshot(snap)
            syncVoiceFromSnapshot(snap)
            _state.update {
                it.copy(
                    screen = AppScreen.Chat(snap),
                    savedLobbies = core.savedLobbies().toImmutableList(),
                    bannerError = null,
                )
            }
            markStartupReadyIfPopulated(snap)
        }.onFailure { err ->
            if (mySessionGen != sessionGen) return
            _state.update {
                it.copy(
                    screen = AppScreen.Home,
                    bannerError = err.message ?: "Could not connect to Lobby",
                )
            }
            _startupReady.value = true
        }
    }

    private fun handleSessionEvent(origin: String, event: MobileSessionEvent) {
        val snap = (_state.value.screen as? AppScreen.Chat)?.snapshot
        val lobbyName = snap?.lobbyName ?: origin.removePrefix("https://").removePrefix("http://")
        val level = _state.value.notificationLevels[origin] ?: MobileNotificationLevel.MENTIONS
        when (event) {
            is MobileSessionEvent.MessageArrived -> {
                val direct = event.mentionsMe || event.repliedToMe
                val eligible = when (level) {
                    MobileNotificationLevel.MENTIONS -> direct
                    MobileNotificationLevel.ALL -> true
                    MobileNotificationLevel.MUTED -> false
                }
                if (eligible && !event.isFromMe && !isAppInForeground() && snap?.meDnd != true) {
                    val body = when {
                        event.content.isNotBlank() -> event.content
                        event.hasAttachments -> "Sent an attachment"
                        else -> "New message"
                    }
                    val kind = when {
                        event.mentionsMe -> "mention"
                        event.repliedToMe -> "reply"
                        else -> "message"
                    }
                    val title = when (kind) {
                        "mention" -> "${event.authorName} mentioned you"
                        "reply" -> "${event.authorName} replied to you"
                        else -> event.authorName
                    }
                    showLobbyNotification(
                        lobbyOrigin = origin,
                        lobbyName = lobbyName,
                        title = title,
                        body = body,
                        kind = kind,
                        messageId = event.messageId,
                    )
                }
            }

            is MobileSessionEvent.AccessRequested -> {
                if (level != MobileNotificationLevel.MUTED && !isAppInForeground() && snap?.meDnd != true) {
                    showLobbyNotification(
                        lobbyOrigin = origin,
                        lobbyName = lobbyName,
                        title = "${event.username} asks to join",
                        body = "Tap to Vouch or Decline",
                        kind = "access_request",
                        messageId = null,
                    )
                } else {
                    emitToast("${event.username} asked to join $lobbyName")
                }
            }

            is MobileSessionEvent.SendFailed -> {
                if (event.draft.isNotBlank()) {
                    val existing = _state.value.drafts[origin].orEmpty()
                    val restored = if (existing.isBlank()) event.draft else "${event.draft}\n$existing"
                    updateDraft(origin, restored)
                }
                emitToast(event.reason)
            }

            is MobileSessionEvent.SendRecovered -> {
                val existing = _state.value.drafts[origin].orEmpty()
                if (event.draft.isNotBlank() && existing.trim() == event.draft.trim()) {
                    updateDraft(origin, "")
                }
            }

            is MobileSessionEvent.AccessRequestGone -> {
                // Already reflected in the next snapshot.
            }

            is MobileSessionEvent.OwnerActed -> {
                emitToast("Updated Member")
            }

            is MobileSessionEvent.Renamed -> {
                emitToast("Display name updated to ${event.username}")
            }

            is MobileSessionEvent.NameTaken -> {
                emitToast("That name is already taken in this Lobby")
            }

            is MobileSessionEvent.LeftLobby -> {
                val session = activeSession
                activeSession = null
                setActiveLobbyOrigin(null)
                lastSnapshots.remove(origin)
                stopVoicePlatform()
                viewModelScope.launch(Dispatchers.Default) {
                    runCatching { session?.finishLeaveLobby() }
                    _state.update {
                        it.copy(
                            screen = AppScreen.Home,
                            savedLobbies = core.savedLobbies().toImmutableList(),
                            voiceNotice = null,
                        )
                    }
                }
                emitToast("Left $lobbyName")
            }
        }
    }

    private fun cacheSnapshot(snapshot: MobileSessionSnapshot) {
        if (snapshot.lobbyName != null || snapshot.messages.isNotEmpty() || snapshot.members.isNotEmpty()) {
            lastSnapshots[snapshot.origin] = snapshot
        }
        prefetchKeyBanners(snapshot)
    }

    private fun prefetchKeyBanners(snapshot: MobileSessionSnapshot) {
        val origin = snapshot.origin
        val blobIds = buildList {
            snapshot.lobbyIconBlobId?.takeIf { it.isNotBlank() }?.let(::add)
            snapshot.members.forEach { m ->
                if (m.id == snapshot.meId || m.inVoice) {
                    m.avatarBlobId?.takeIf { it.isNotBlank() }?.let(::add)
                }
            }
        }
        if (blobIds.isEmpty()) return
        viewModelScope.launch(Dispatchers.Main.immediate) {
            blobIds.forEach { blobId -> banners.ensureLoaded(origin, blobId) }
        }
    }

    private fun seedSnapshot(origin: String, saved: MobileLobby?): MobileSessionSnapshot {
        val cached = lastSnapshots[origin]
        if (cached != null) {
            return cached.copy(
                phase = MobilePhase.CONNECTING,
                phaseDetail = "Connecting…",
                lobbyName = cached.lobbyName ?: saved?.name,
                lobbyIconBlobId = cached.lobbyIconBlobId ?: saved?.iconBlobId,
                inVoice = false,
                voice = idleVoiceState(),
                members = cached.members.map { m ->
                    if (m.id == cached.meId) {
                        m.copy(inVoice = false, muted = false, deafened = false, speaking = false)
                    } else {
                        m
                    }
                },
                pendingMessages = emptyList(),
                typingLine = null,
                lastIssue = null,
            )
        }
        return MobileSessionSnapshot(
            origin = origin,
            phase = MobilePhase.CONNECTING,
            phaseDetail = "Connecting…",
            lobbyName = saved?.name,
            lobbyIconBlobId = saved?.iconBlobId,
            uploadMaxBytes = saved?.uploadMaxBytes ?: 0uL,
            capabilities = saved?.capabilities ?: defaultCapabilities(),
            meId = null,
            meUsername = null,
            meEmail = null,
            meIsOwner = false,
            meDnd = false,
            inVoice = false,
            voice = idleVoiceState(),
            members = emptyList(),
            emotes = emptyList(),
            messages = emptyList(),
            pendingMessages = emptyList(),
            draftAttachments = emptyList(),
            accessRequests = emptyList(),
            typingLine = null,
            search = emptySearchState(),
            hasOlder = false,
            loadingOlder = false,
            historyBeginning = false,
            historyStatus = MobileHistoryStatus.NotLoaded,
            ownerActing = false,
            needsAuthReason = null,
            lastIssue = null,
        )
    }

    private fun mutateCurrentChatSnapshot(transform: (MobileSessionSnapshot) -> MobileSessionSnapshot) {
        _state.update { current ->
            val chat = current.screen as? AppScreen.Chat ?: return@update current
            current.copy(screen = AppScreen.Chat(transform(chat.snapshot)))
        }
    }

    private fun defaultCapabilities() = MobileCapabilities(
        emotes7tv = false,
        push = false,
        voice = false,
        screenShare = false,
        ink = false,
    )

    private fun idleVoiceState() = MobileVoiceState(
        phase = MobileVoicePhase.IDLE,
        muted = false,
        deafened = false,
        speakingIds = emptyList(),
        rttMs = null,
        mediaPath = null,
    )

    private fun emptySearchState() = MobileSearchState(
        query = "",
        results = emptyList(),
        hasMore = false,
        loading = false,
        error = null,
    )

    private fun syncVoiceFromSnapshot(snapshot: MobileSessionSnapshot) {
        val voice = snapshot.voice
        val active = voice.phase != MobileVoicePhase.IDLE
        val statusText = when (voice.phase) {
            MobileVoicePhase.IDLE -> ""
            MobileVoicePhase.JOINING -> "Joining Voice…"
            MobileVoicePhase.RECONNECTING -> "Reconnecting Voice…"
            MobileVoicePhase.IN_VOICE -> "In Voice"
        }
        voicePlatform.syncVoiceSession(
            lobbyName = snapshot.lobbyName ?: snapshot.origin,
            active = active,
            muted = voice.muted,
            deafened = voice.deafened,
            statusText = statusText,
        )
    }

    private fun stopVoicePlatform() {
        voicePlatform.syncVoiceSession(
            lobbyName = "",
            active = false,
            muted = false,
            deafened = false,
            statusText = "",
        )
    }

    private fun closeSessionAsync() {
        sessionGen++
        stopVoicePlatform()
        val session = activeSession ?: return
        activeSession = null
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { session.disconnect() }
        }
    }

    override fun onCleared() {
        sessionGen++
        entryGen++
        setActiveLobbyOrigin(null)
        stopNetworkMonitor()
        stopPushTokenMonitor()
        stopNavigationMonitor()
        voicePlatform.release()
        activeEntry = null
        val session = activeSession
        activeSession = null
        if (session != null) {
            runCatching { session.disconnect() }
        }
        super.onCleared()
    }

    private companion object {
        const val STARTUP_SPLASH_MAX_MS = 450L
    }
}
