package io.github.frisksitron.lobby.mobile.model

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import coil3.ImageLoader
import io.github.frisksitron.lobby.mobile.createLobbyImageLoader
import io.github.frisksitron.lobby.mobile.createPlatformTokenStore
import io.github.frisksitron.lobby.mobile.createVoicePlatformController
import io.github.frisksitron.lobby.mobile.observeNetworkChanges
import io.github.frisksitron.lobby.mobile.platformDataDir
import io.github.frisksitron.lobby.mobile.platformName
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.lobby_ffi.EntryListener
import uniffi.lobby_ffi.LobbyCore
import uniffi.lobby_ffi.MobileEntry
import uniffi.lobby_ffi.MobileEntryStep
import uniffi.lobby_ffi.MobileEntryView
import uniffi.lobby_ffi.MobileLobby
import uniffi.lobby_ffi.MobileLobbyProbe
import uniffi.lobby_ffi.MobilePendingMessage
import uniffi.lobby_ffi.MobilePhase
import uniffi.lobby_ffi.MobileSession
import uniffi.lobby_ffi.MobileSessionSnapshot
import uniffi.lobby_ffi.MobileVoicePhase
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
    val probeInFlight: Boolean = false,
    val probeResult: MobileLobbyProbe? = null,
    val probeError: String? = null,
    val bannerError: String? = null,
    val voiceNotice: String? = null,
)

class LobbyAppModel : ViewModel() {
    private val core: LobbyCore = LobbyCore(
        dataDir = platformDataDir(),
        allowHttp = false,
        tokenStore = createPlatformTokenStore(),
    )

    private val voicePlatform = createVoicePlatformController()
    val speakerphoneOn: StateFlow<Boolean> = voicePlatform.speakerphoneOn
    val audioRouteLabel: StateFlow<String> = voicePlatform.audioRouteLabel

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
    private val preConnectSends = mutableMapOf<String, MutableList<String>>()
    private var optimisticNonceCounter = 0L

    @Volatile
    private var entryGen: Long = 0L

    @Volatile
    private var sessionGen: Long = 0L
    private val stopNetworkMonitor: () -> Unit

    private val initialSavedLobbies = core.savedLobbies().toImmutableList()
    private val initialLastOrigin = core.lastActiveOrigin()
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

    private val _state = MutableStateFlow(
        AppUiState(
            screen = initialScreen,
            clientVersion = core.clientVersion(),
            savedLobbies = initialSavedLobbies,
            drafts = initialDrafts,
        ),
    )
    val state: StateFlow<AppUiState> = _state.asStateFlow()

    init {
        voicePlatform.registerActions(
            onToggleMute = { toggleMute() },
            onLeaveVoice = { leaveVoice() },
        )
        stopNetworkMonitor = observeNetworkChanges {
            banners.retryFailed()
            activeSession?.probeNow()
        }
        autoResumeIfAvailable()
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
            }
        }
    }

    fun probeLobby(address: String) {
        val trimmed = address.trim()
        if (trimmed.isEmpty()) return
        _state.update { it.copy(probeInFlight = true, probeResult = null, probeError = null) }
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { core.probeLobby(trimmed) }
                .onSuccess { info ->
                    _state.update {
                        it.copy(probeInFlight = false, probeResult = info, probeError = null)
                    }
                }
                .onFailure { err ->
                    _state.update {
                        it.copy(
                            probeInFlight = false,
                            probeResult = null,
                            probeError = err.message ?: "Failed to reach Lobby",
                        )
                    }
                }
        }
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
        // Optimistically navigate to Chat immediately with cached messages & persisted Lobby metadata.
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
        lastSnapshots.remove(origin)
        // Optimistically remove from UI before disk write completes.
        _state.update {
            it.copy(
                savedLobbies = it.savedLobbies.filterNot { lobby -> lobby.origin == origin }.toImmutableList(),
                drafts = it.drafts - origin,
            )
        }
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { core.removeSavedLobby(origin) }
            _state.update { it.copy(savedLobbies = core.savedLobbies().toImmutableList()) }
        }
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
    fun entryBack() = activeEntry?.back()

    fun updateDraft(origin: String, text: String) {
        _state.update {
            val next = if (text.isEmpty()) it.drafts - origin else it.drafts + (origin to text)
            it.copy(drafts = next)
        }
        viewModelScope.launch(Dispatchers.Default) {
            runCatching { core.saveUnsentDraft(origin, text) }
        }
    }

    fun sendMessage(text: String) {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return
        val session = activeSession
        val currentOrigin = (_state.value.screen as? AppScreen.Chat)?.snapshot?.origin
        if (currentOrigin != null) {
            updateDraft(currentOrigin, "")
        }
        // Optimistically surface the pending bubble immediately before the FFI round-trip echoes back.
        mutateCurrentChatSnapshot { snap ->
            val nonce = "__opt_${++optimisticNonceCounter}"
            val queued = snap.phase != MobilePhase.CONNECTED
            snap.copy(
                pendingMessages = snap.pendingMessages + MobilePendingMessage(
                    nonce = nonce,
                    content = trimmed,
                    queued = queued,
                ),
            )
        }
        if (session != null) {
            session.sendMessage(trimmed)
        } else if (currentOrigin != null) {
            synchronized(preConnectSends) {
                preConnectSends.getOrPut(currentOrigin) { mutableListOf() }.add(trimmed)
            }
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
        val lobbyName = (_state.value.screen as? AppScreen.Chat)?.snapshot?.lobbyName ?: "Lobby"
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
        // Optimistically clear active Voice UI immediately.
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
        mutateCurrentChatSnapshot { snap ->
            val nextMuted = !snap.voice.muted
            // Unmuting also undeafens per Lobby's server rule (`deafened => muted`).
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

    fun dismissVoiceNotice() {
        _state.update { it.copy(voiceNotice = null) }
    }

    fun vouch(requestId: String) {
        mutateCurrentChatSnapshot { snap ->
            snap.copy(accessRequests = snap.accessRequests.filterNot { it.id == requestId })
        }
        activeSession?.vouch(requestId)
    }

    fun decline(requestId: String) {
        mutateCurrentChatSnapshot { snap ->
            snap.copy(accessRequests = snap.accessRequests.filterNot { it.id == requestId })
        }
        activeSession?.decline(requestId)
    }

    fun signOut() {
        sessionGen++
        stopVoicePlatform()
        val session = activeSession ?: return
        val origin = session.origin()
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
            runCatching { session.signOut() }
            _state.update { it.copy(savedLobbies = core.savedLobbies().toImmutableList()) }
        }
    }

    fun backToLobbies() {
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
        stopVoicePlatform()
        activeSession?.let { old -> runCatching { old.disconnect() } }
        activeSession = null
        runCatching {
            core.connectLobby(
                origin = origin,
                listener = object : SessionListener {
                    override fun onUpdate(snapshot: MobileSessionSnapshot) {
                        if (mySessionGen != sessionGen) return
                        cacheSnapshot(snapshot)
                        syncVoiceFromSnapshot(snapshot)
                        _state.update {
                            it.copy(
                                screen = AppScreen.Chat(snapshot),
                                savedLobbies = core.savedLobbies().toImmutableList(),
                            )
                        }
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
            queued.forEach { session.sendMessage(it) }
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
        }.onFailure { err ->
            if (mySessionGen != sessionGen) return
            _state.update {
                it.copy(
                    screen = AppScreen.Home,
                    bannerError = err.message ?: "Could not connect to Lobby",
                )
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
                lastIssue = null,
            )
        }
        return MobileSessionSnapshot(
            origin = origin,
            phase = MobilePhase.CONNECTING,
            phaseDetail = "Connecting…",
            lobbyName = saved?.name,
            lobbyIconBlobId = saved?.iconBlobId,
            meId = null,
            meUsername = null,
            inVoice = false,
            voice = idleVoiceState(),
            members = emptyList(),
            emotes = emptyList(),
            messages = emptyList(),
            pendingMessages = emptyList(),
            accessRequests = emptyList(),
            hasOlder = false,
            loadingOlder = false,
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

    private fun idleVoiceState() = MobileVoiceState(
        phase = MobileVoicePhase.IDLE,
        muted = false,
        deafened = false,
        speakingIds = emptyList(),
        rttMs = null,
        mediaPath = null,
    )

    private fun syncVoiceFromSnapshot(snapshot: MobileSessionSnapshot) {
        val voice = snapshot.voice
        val active = voice.phase != MobileVoicePhase.IDLE
        val statusText = when (voice.phase) {
            MobileVoicePhase.IDLE -> ""
            MobileVoicePhase.JOINING -> "Joining Voice…"
            MobileVoicePhase.RECONNECTING -> "Reconnecting Voice…"
            MobileVoicePhase.IN_VOICE -> buildString {
                append("In Voice")
                if (voice.rttMs != null) {
                    append(" · ${voice.rttMs}ms")
                }
                if (voice.mediaPath != null) {
                    append(" ${voice.mediaPath}")
                }
            }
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
        stopNetworkMonitor()
        voicePlatform.release()
        activeEntry = null
        val session = activeSession
        activeSession = null
        if (session != null) {
            runCatching { session.disconnect() }
        }
        super.onCleared()
    }
}
