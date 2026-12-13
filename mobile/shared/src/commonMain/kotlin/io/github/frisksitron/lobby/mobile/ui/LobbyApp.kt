package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.frisksitron.lobby.mobile.HapticKind
import io.github.frisksitron.lobby.mobile.model.AppScreen
import io.github.frisksitron.lobby.mobile.model.AppUiState
import io.github.frisksitron.lobby.mobile.model.LocalBannerCache
import io.github.frisksitron.lobby.mobile.model.LocalLobbyImageLoader
import io.github.frisksitron.lobby.mobile.model.LobbyAppModel
import io.github.frisksitron.lobby.mobile.model.rememberBannerBitmap
import io.github.frisksitron.lobby.mobile.rememberHaptics
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import io.github.frisksitron.lobby.mobile.theme.LobbyTheme
import uniffi.lobby_ffi.MobileLobby
import uniffi.lobby_ffi.MobileNotificationLevel

private enum class ScreenRoute {
    HOME,
    ENTRY,
    CHAT,
}

private fun AppScreen.route(): ScreenRoute = when (this) {
    is AppScreen.Home -> ScreenRoute.HOME
    is AppScreen.Entry -> ScreenRoute.ENTRY
    is AppScreen.Chat -> ScreenRoute.CHAT
}

@Composable
fun LobbyApp(model: LobbyAppModel = viewModel { LobbyAppModel() }) {
    val state by model.state.collectAsState()
    val speakerphoneOn by model.speakerphoneOn.collectAsState()
    val audioRouteLabel by model.audioRouteLabel.collectAsState()
    val availableRoutes by model.availableAudioRoutes.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }

    // Retain the latest Entry/Chat payloads solely for smooth exit animations while keeping
    // the active route bound directly to the live `state.screen` updates.
    var lastEntry by remember { mutableStateOf<AppScreen.Entry?>(null) }
    var lastChat by remember { mutableStateOf<AppScreen.Chat?>(null) }
    when (val current = state.screen) {
        is AppScreen.Entry -> lastEntry = current
        is AppScreen.Chat -> lastChat = current
        is AppScreen.Home -> Unit
    }

    LaunchedEffect(model) {
        model.toasts.collect { message ->
            snackbarHostState.showSnackbar(message)
        }
    }

    CompositionLocalProvider(
        LocalBannerCache provides model.banners,
        LocalLobbyImageLoader provides model.imageLoader,
    ) {
        LobbyTheme {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(LobbyColors.Sheet),
            ) {
                AnimatedContent(
                    targetState = state.screen.route(),
                    transitionSpec = {
                        val forward = targetState.ordinal >= initialState.ordinal
                        val slideIn = slideInHorizontally(tween(240)) { w -> if (forward) w / 6 else -w / 6 }
                        val slideOut = slideOutHorizontally(tween(180)) { w -> if (forward) -w / 10 else w / 10 }
                        (fadeIn(tween(220)) + slideIn) togetherWith (fadeOut(tween(150)) + slideOut)
                    },
                    label = "appScreen",
                ) { route ->
                    when (route) {
                        ScreenRoute.HOME -> HomeScreen(
                            state = state,
                            onAddLobby = { model.startEntry() },
                            onOpenLobby = { model.openSavedLobby(it) },
                            onRemoveLobby = { model.removeSavedLobby(it) },
                        )

                        ScreenRoute.ENTRY -> {
                            val entryScreen = (state.screen as? AppScreen.Entry) ?: lastEntry
                            if (entryScreen != null) {
                                EntryScreen(
                                    view = entryScreen.view,
                                    onCancel = { model.cancelEntry() },
                                    onConnectAddress = { model.entryConnect(it) },
                                    onEdited = { model.entryEdited() },
                                    onSendCode = { model.entrySendCode(it) },
                                    onResend = { model.entryResendCode() },
                                    onSubmitCode = { model.entrySubmitCode(it) },
                                    onPickName = { model.entryPickName(it) },
                                    onCheckNow = { model.entryCheckNow() },
                                    onGoTo = { model.entryGoTo(it) },
                                    onBack = { model.entryBack() },
                                )
                            }
                        }

                        ScreenRoute.CHAT -> {
                            val chatScreen = (state.screen as? AppScreen.Chat) ?: lastChat
                            if (chatScreen != null) {
                                val origin = chatScreen.snapshot.origin
                                ChatScreen(
                                    snapshot = chatScreen.snapshot,
                                    draft = state.drafts[origin].orEmpty(),
                                    onDraftChange = { model.updateDraft(origin, it) },
                                    seenBeforeId = state.seenBeforeByOrigin[origin],
                                    onMarkSeen = { messageId -> model.markSeen(origin, messageId) },
                                    onClearSeenDivider = { model.clearSeenDivider(origin) },
                                    voiceNotice = state.voiceNotice,
                                    voiceSettings = state.voiceSettings,
                                    onUpdateVoiceSettings = { model.updateVoiceSettings(it) },
                                    speakerphoneOn = speakerphoneOn,
                                    audioRouteLabel = audioRouteLabel,
                                    availableAudioRoutes = availableRoutes,
                                    sevenTvResults = state.sevenTvResults,
                                    sevenTvLoading = state.sevenTvLoading,
                                    sevenTvError = state.sevenTvError,
                                    sevenTvSetName = state.sevenTvSetName,
                                    onSearchSevenTv = { model.searchSevenTv(it) },
                                    onAddSevenTvEmote = { model.addSevenTvEmote(it) },
                                    onRemoveEmote = { model.removeEmote(it) },
                                    onBackToLobbies = { model.backToLobbies() },
                                    onSendMessage = { text, replyTo -> model.sendMessage(text, replyTo) },
                                    onEditMessage = { id, content -> model.editMessage(id, content) },
                                    onDeleteMessage = { id -> model.deleteMessage(id) },
                                    onToggleReaction = { id, emoji, reacted ->
                                        model.toggleReaction(id, emoji, reacted)
                                    },
                                    onAttachResult = { result -> model.handlePickedAttachment(result) },
                                    onRetryAttachment = { id -> model.retryAttachment(id) },
                                    onRemoveAttachment = { id -> model.removeAttachment(id) },
                                    onSearch = { q -> model.searchMessages(q) },
                                    onSearchMore = { model.searchMoreMessages() },
                                    onClearSearch = { model.clearSearch() },
                                    notificationLevel = state.notificationLevels[origin]
                                        ?: MobileNotificationLevel.MENTIONS,
                                    onSetNotificationLevel = { level ->
                                        model.setNotificationLevel(origin, level)
                                    },
                                    onSetDnd = { dnd -> model.setDnd(dnd) },
                                    onRename = { name -> model.renameMe(name) },
                                    onSetMemberVolume = { userId, vol -> model.setMemberVolume(userId, vol) },
                                    onUploadProfileBanner = { bytes, zoom, panX, panY ->
                                        model.uploadProfileBanner(bytes, zoom, panX, panY)
                                    },
                                    onRemoveProfileBanner = { model.removeProfileBanner() },
                                    onUploadLobbyBanner = { bytes, zoom, panX, panY ->
                                        model.uploadLobbyBanner(bytes, zoom, panX, panY)
                                    },
                                    onRemoveLobbyBanner = { model.removeLobbyBanner() },
                                    onMakeOwner = { model.makeOwner(it) },
                                    onRemoveMember = { model.removeMember(it) },
                                    onLeaveLobby = { model.leaveLobby() },
                                    onHandOverAndLeave = { model.handOverAndLeave(it) },
                                    onShareAttachment = { att -> model.shareAttachment(origin, att) },
                                    onSaveAttachment = { att -> model.saveAttachment(origin, att) },
                                    onShowToast = { msg -> model.emitToast(msg) },
                                    onLoadOlder = { model.loadOlderMessages() },
                                    onRetry = { model.retryConnection() },
                                    onJoinVoice = { model.joinVoice() },
                                    onLeaveVoice = { model.leaveVoice() },
                                    onToggleMute = { model.toggleMute() },
                                    onToggleDeafen = { model.toggleDeafen() },
                                    onToggleSpeakerphone = { model.toggleSpeakerphone() },
                                    onSelectAudioRoute = { id -> model.selectAudioRoute(id) },
                                    onDismissVoiceNotice = { model.dismissVoiceNotice() },
                                    onVouch = { model.vouch(it) },
                                    onDecline = { model.decline(it) },
                                    onSignOut = { model.signOut() },
                                    onSignInAgain = { model.startEntry(prefillAddress = origin) },
                                )
                            }
                        }
                    }
                }

                SnackbarHost(
                    hostState = snackbarHostState,
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .navigationBarsPadding()
                        .padding(horizontal = 16.dp, vertical = 14.dp),
                ) { data ->
                    Snackbar(
                        snackbarData = data,
                        shape = RoundedCornerShape(LobbyRadius.Control),
                        containerColor = LobbyColors.Elevated,
                        contentColor = LobbyColors.Foreground,
                        actionColor = LobbyColors.Accent,
                    )
                }
            }
        }
    }
}

@Composable
private fun HomeScreen(
    state: AppUiState,
    onAddLobby: () -> Unit,
    onOpenLobby: (String) -> Unit,
    onRemoveLobby: (String) -> Unit,
) {
    val haptics = rememberHaptics()
    var confirmRemoveLobby by remember { mutableStateOf<MobileLobby?>(null) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(LobbyColors.Sheet)
            .statusBarsPadding()
            .navigationBarsPadding(),
    ) {
        // Top chrome header
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "Lobbies",
                style = MaterialTheme.typography.headlineMedium,
                color = LobbyColors.Foreground,
            )
            if (state.savedLobbies.isNotEmpty()) {
                val shape = RoundedCornerShape(LobbyRadius.Control)
                Surface(
                    color = LobbyColors.Primary,
                    shape = shape,
                    border = BorderStroke(1.dp, Color.White.copy(alpha = 0.14f)),
                    modifier = Modifier
                        .heightIn(min = 44.dp)
                        .clip(shape)
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = ripple(color = Color.White),
                        ) {
                            haptics(HapticKind.TICK)
                            onAddLobby()
                        },
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 15.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(7.dp),
                    ) {
                        Icon(
                            imageVector = LobbyIcons.Plus,
                            contentDescription = null,
                            tint = LobbyColors.Foreground,
                            modifier = Modifier.size(18.dp),
                        )
                        Text(
                            text = "Add Lobby",
                            style = MaterialTheme.typography.labelLarge,
                            color = LobbyColors.Foreground,
                        )
                    }
                }
            }
        }

        // All-4-corners rounded `#0B0E17` Page Surface matching desktop `Surface::Page`
        Surface(
            color = LobbyColors.Background,
            shape = RoundedCornerShape(LobbyRadius.Page),
            border = BorderStroke(1.dp, LobbyColors.Border),
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .padding(start = 6.dp, end = 6.dp, bottom = 6.dp),
        ) {
            Box(modifier = Modifier.fillMaxSize()) {
                if (state.savedLobbies.isEmpty()) {
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(horizontal = 28.dp, vertical = 24.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        if (state.bannerError != null) {
                            Surface(
                                color = LobbyColors.DangerSurface,
                                shape = RoundedCornerShape(LobbyRadius.Control),
                                border = BorderStroke(1.dp, LobbyColors.Danger.copy(alpha = 0.25f)),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Row(
                                    modifier = Modifier.padding(14.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    Icon(
                                        imageVector = LobbyIcons.AlertCircle,
                                        contentDescription = null,
                                        tint = LobbyColors.DangerText,
                                        modifier = Modifier.size(18.dp),
                                    )
                                    Text(
                                        text = state.bannerError,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = LobbyColors.DangerText,
                                    )
                                }
                            }
                        }

                        Spacer(Modifier.weight(1f))

                        LobbyIconDisc(
                            icon = LobbyIcons.MessageSquare,
                            size = 64.dp,
                            accent = LobbyColors.Accent,
                        )
                        Spacer(Modifier.height(20.dp))
                        Text(
                            text = "Welcome to Lobby",
                            style = MaterialTheme.typography.titleLarge,
                            color = LobbyColors.Foreground,
                            textAlign = TextAlign.Center,
                        )
                        Spacer(Modifier.height(8.dp))
                        Text(
                            text = "Enter your friend group's Lobby address to sign in with a Magic Code.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = LobbyColors.MutedForeground,
                            textAlign = TextAlign.Center,
                        )
                        Spacer(Modifier.height(24.dp))
                        val ctaShape = RoundedCornerShape(LobbyRadius.Control)
                        Surface(
                            color = LobbyColors.Primary,
                            shape = ctaShape,
                            border = BorderStroke(1.dp, Color.White.copy(alpha = 0.14f)),
                            modifier = Modifier
                                .heightIn(min = 52.dp)
                                .clip(ctaShape)
                                .clickable(
                                    interactionSource = remember { MutableInteractionSource() },
                                    indication = ripple(color = Color.White),
                                ) {
                                    haptics(HapticKind.CONFIRM)
                                    onAddLobby()
                                },
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 24.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Icon(
                                    imageVector = LobbyIcons.Plus,
                                    contentDescription = null,
                                    tint = LobbyColors.Foreground,
                                    modifier = Modifier.size(18.dp),
                                )
                                Text(
                                    text = "Join a Lobby",
                                    style = MaterialTheme.typography.labelLarge,
                                    color = LobbyColors.Foreground,
                                )
                            }
                        }

                        Spacer(Modifier.weight(1.3f))

                        Text(
                            text = "Lobby ${state.clientVersion}",
                            style = MaterialTheme.typography.labelSmall,
                            color = LobbyColors.MutedForeground.copy(alpha = 0.55f),
                        )
                    }
                } else {
                    Column(modifier = Modifier.fillMaxSize()) {
                        LazyColumn(
                            modifier = Modifier
                                .weight(1f)
                                .fillMaxWidth(),
                            contentPadding = PaddingValues(horizontal = 14.dp, vertical = 16.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            if (state.bannerError != null) {
                                item(key = "__banner_error__") {
                                    Surface(
                                        color = LobbyColors.DangerSurface,
                                        shape = RoundedCornerShape(LobbyRadius.Control),
                                        border = BorderStroke(1.dp, LobbyColors.Danger.copy(alpha = 0.25f)),
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        Row(
                                            modifier = Modifier.padding(14.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                                        ) {
                                            Icon(
                                                imageVector = LobbyIcons.AlertCircle,
                                                contentDescription = null,
                                                tint = LobbyColors.DangerText,
                                                modifier = Modifier.size(18.dp),
                                            )
                                            Text(
                                                text = state.bannerError,
                                                style = MaterialTheme.typography.bodySmall,
                                                color = LobbyColors.DangerText,
                                            )
                                        }
                                    }
                                }
                            }

                            items(state.savedLobbies, key = { it.origin }) { lobby ->
                                SavedLobbyCard(
                                    lobby = lobby,
                                    hasDraft = !state.drafts[lobby.origin].isNullOrBlank(),
                                    onClick = {
                                        haptics(HapticKind.TICK)
                                        onOpenLobby(lobby.origin)
                                    },
                                    onRequestRemove = { confirmRemoveLobby = lobby },
                                )
                            }
                        }

                        Text(
                            text = "Lobby ${state.clientVersion}",
                            style = MaterialTheme.typography.labelSmall,
                            color = LobbyColors.MutedForeground.copy(alpha = 0.55f),
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(bottom = 16.dp, top = 6.dp),
                            textAlign = TextAlign.Center,
                        )
                    }
                }
            }
        }
    }

    confirmRemoveLobby?.let { lobby ->
        AlertDialog(
            onDismissRequest = { confirmRemoveLobby = null },
            containerColor = LobbyColors.Popover,
            titleContentColor = LobbyColors.Foreground,
            textContentColor = LobbyColors.ChromeSecondary,
            shape = RoundedCornerShape(LobbyRadius.Overlay),
            title = {
                Text(
                    text = "Remove ${lobby.name}?",
                    style = MaterialTheme.typography.titleMedium,
                )
            },
            text = {
                Text(
                    text = "This removes ${lobby.name} from your list on this device. You can add it again any time.",
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmRemoveLobby = null
                        haptics(HapticKind.CONFIRM)
                        onRemoveLobby(lobby.origin)
                    },
                ) {
                    Text("Remove", color = LobbyColors.Danger)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmRemoveLobby = null }) {
                    Text("Cancel", color = LobbyColors.ChromeSecondary)
                }
            },
        )
    }
}

@Composable
private fun SavedLobbyCard(
    lobby: MobileLobby,
    hasDraft: Boolean,
    onClick: () -> Unit,
    onRequestRemove: () -> Unit,
) {
    val banner = rememberBannerBitmap(lobby.origin, lobby.iconBlobId)
    val shape = RoundedCornerShape(LobbyRadius.Page)
    var menuExpanded by remember { mutableStateOf(false) }

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(72.dp)
            .clip(shape)
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = ripple(color = LobbyColors.Accent),
                onClick = onClick,
            ),
    ) {
        FullBleedBannerBackdrop(
            bitmap = banner,
            cornerRadius = LobbyRadius.Page,
            modifier = Modifier.fillMaxSize(),
        )
        Row(
            modifier = Modifier
                .fillMaxSize()
                .padding(start = 16.dp, end = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                BannerShadowedText(
                    text = lobby.name,
                    style = MaterialTheme.typography.titleMedium,
                    color = LobbyColors.Foreground,
                    maxLines = 1,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    BannerShadowedText(
                        text = lobby.origin.removePrefix("https://").removePrefix("http://"),
                        style = MaterialTheme.typography.bodySmall,
                        color = LobbyColors.ChromeSecondary,
                        maxLines = 1,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (hasDraft) {
                        Surface(
                            color = Color.Black.copy(alpha = 0.45f),
                            shape = RoundedCornerShape(6.dp),
                        ) {
                            Text(
                                text = "Draft",
                                style = MaterialTheme.typography.labelSmall,
                                color = LobbyColors.Accent,
                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                            )
                        }
                    }
                }
            }

            Box {
                LobbyIconButton(
                    icon = LobbyIcons.MoreVertical,
                    contentDescription = "Lobby options",
                    onClick = { menuExpanded = true },
                    containerColor = Color.Black.copy(alpha = 0.42f),
                    contentColor = LobbyColors.Foreground,
                    size = 40.dp,
                    iconSize = 19.dp,
                )
                DropdownMenu(
                    expanded = menuExpanded,
                    onDismissRequest = { menuExpanded = false },
                    containerColor = LobbyColors.Popover,
                    shape = RoundedCornerShape(LobbyRadius.Control),
                    border = BorderStroke(1.dp, LobbyColors.Border),
                ) {
                    DropdownMenuItem(
                        text = {
                            Text(
                                "Remove from device",
                                style = MaterialTheme.typography.bodyMedium,
                                color = LobbyColors.DangerText,
                            )
                        },
                        leadingIcon = {
                            Icon(
                                imageVector = LobbyIcons.Trash,
                                contentDescription = null,
                                tint = LobbyColors.DangerText,
                                modifier = Modifier.size(18.dp),
                            )
                        },
                        onClick = {
                            menuExpanded = false
                            onRequestRemove()
                        },
                    )
                }
            }
        }
        Box(
            modifier = Modifier
                .fillMaxSize()
                .border(1.dp, Color.White.copy(alpha = 0.12f), shape),
        )
    }
}
