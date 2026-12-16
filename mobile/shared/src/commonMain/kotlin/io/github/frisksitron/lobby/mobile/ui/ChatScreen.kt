package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import io.github.frisksitron.lobby.mobile.AudioRouteOption
import io.github.frisksitron.lobby.mobile.HapticKind
import io.github.frisksitron.lobby.mobile.PickResult
import io.github.frisksitron.lobby.mobile.PlatformBackHandler
import io.github.frisksitron.lobby.mobile.copyTextToClipboard
import io.github.frisksitron.lobby.mobile.model.LobbyMediaRequest
import io.github.frisksitron.lobby.mobile.model.LocalLobbyImageLoader
import io.github.frisksitron.lobby.mobile.model.rememberBannerBitmap
import io.github.frisksitron.lobby.mobile.rememberDocumentPicker
import io.github.frisksitron.lobby.mobile.rememberHaptics
import io.github.frisksitron.lobby.mobile.rememberPhotoPicker
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import kotlinx.collections.immutable.ImmutableMap
import kotlinx.collections.immutable.toImmutableMap
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.lobby_ffi.MobileAccessRequest
import uniffi.lobby_ffi.MobileAttachment
import uniffi.lobby_ffi.MobileDraftAttachment
import uniffi.lobby_ffi.MobileDraftStatus
import uniffi.lobby_ffi.MobileEmote
import uniffi.lobby_ffi.MobileHistoryStatus
import uniffi.lobby_ffi.MobileMember
import uniffi.lobby_ffi.MobileMessage
import uniffi.lobby_ffi.MobileNotificationLevel
import uniffi.lobby_ffi.MobilePhase
import uniffi.lobby_ffi.MobileReaction
import uniffi.lobby_ffi.MobileSessionSnapshot
import uniffi.lobby_ffi.MobileSevenTvEmote
import uniffi.lobby_ffi.MobileVoiceSettings
import kotlin.math.roundToInt

private sealed interface ComposerMode {
    data object Normal : ComposerMode
    data class Replying(val message: MobileMessage) : ComposerMode
    data class Editing(val message: MobileMessage, val stashedDraft: String) : ComposerMode
}

@Composable
fun ChatScreen(
    snapshot: MobileSessionSnapshot,
    draft: String,
    onDraftChange: (String) -> Unit,
    seenBeforeId: String?,
    onMarkSeen: (String) -> Unit,
    onClearSeenDivider: () -> Unit,
    voiceNotice: String?,
    voiceSettings: MobileVoiceSettings,
    onUpdateVoiceSettings: (MobileVoiceSettings) -> Unit,
    speakerphoneOn: Boolean,
    audioRouteLabel: String,
    availableAudioRoutes: List<AudioRouteOption>,
    sevenTvResults: List<MobileSevenTvEmote>,
    sevenTvLoading: Boolean,
    sevenTvError: String?,
    sevenTvSetName: String?,
    onSearchSevenTv: (String) -> Unit,
    onAddSevenTvEmote: (MobileSevenTvEmote) -> Unit,
    onRemoveEmote: (String) -> Unit,
    onBackToLobbies: () -> Unit,
    onSendMessage: (String, replyToMessageId: String?) -> Unit,
    onEditMessage: (messageId: String, content: String) -> Unit,
    onDeleteMessage: (messageId: String) -> Unit,
    onToggleReaction: (messageId: String, emoji: String, currentlyReacted: Boolean) -> Unit,
    onAttachResult: (PickResult) -> Unit,
    onRetryAttachment: (String) -> Unit,
    onRemoveAttachment: (String) -> Unit,
    onSearch: (String) -> Unit,
    onSearchMore: () -> Unit,
    onClearSearch: () -> Unit,
    notificationLevel: MobileNotificationLevel,
    onSetNotificationLevel: (MobileNotificationLevel) -> Unit,
    onSetDnd: (Boolean) -> Unit,
    onRename: (String) -> Unit,
    onSetMemberVolume: (userId: String, volumePercent: Int) -> Unit,
    onUploadProfileBanner: (ByteArray, Float, Float, Float) -> Unit,
    onRemoveProfileBanner: () -> Unit,
    onUploadLobbyBanner: (ByteArray, Float, Float, Float) -> Unit,
    onRemoveLobbyBanner: () -> Unit,
    onMakeOwner: (String) -> Unit,
    onRemoveMember: (String) -> Unit,
    onLeaveLobby: () -> Unit,
    onHandOverAndLeave: (String) -> Unit,
    onShareAttachment: (MobileAttachment) -> Unit,
    onSaveAttachment: (MobileAttachment) -> Unit,
    onShowToast: (String) -> Unit,
    onLoadOlder: () -> Unit,
    onRetry: () -> Unit,
    onJoinVoice: () -> Unit,
    onLeaveVoice: () -> Unit,
    onToggleMute: () -> Unit,
    onToggleDeafen: () -> Unit,
    onToggleSpeakerphone: () -> Unit,
    onSelectAudioRoute: (String) -> Unit,
    onDismissVoiceNotice: () -> Unit,
    onVouch: (String) -> Unit,
    onDecline: (String) -> Unit,
    onSignOut: () -> Unit,
    onSignInAgain: () -> Unit,
) {
    val haptics = rememberHaptics()
    val coroutineScope = rememberCoroutineScope()
    val listState = rememberLazyListState()

    var showMembersSheet by remember(snapshot.origin) { mutableStateOf(false) }
    var showSearchSheet by remember(snapshot.origin) { mutableStateOf(false) }
    var showAttachSheet by remember(snapshot.origin) { mutableStateOf(false) }
    var showEmotePicker by remember(snapshot.origin) { mutableStateOf(false) }
    var showAudioRouteSheet by remember(snapshot.origin) { mutableStateOf(false) }
    var dismissedIssue by remember(snapshot.origin) { mutableStateOf<String?>(null) }
    var emoteReactionTarget by remember(snapshot.origin) { mutableStateOf<MobileMessage?>(null) }
    var actionSheetMessage by remember(snapshot.origin) { mutableStateOf<MobileMessage?>(null) }
    var confirmDeleteMessage by remember(snapshot.origin) { mutableStateOf<MobileMessage?>(null) }
    var lightboxAttachment by remember(snapshot.origin) { mutableStateOf<MobileAttachment?>(null) }
    var selectedFileAttachment by remember(snapshot.origin) { mutableStateOf<MobileAttachment?>(null) }
    var selectedMemberId by remember(snapshot.origin) { mutableStateOf<String?>(null) }
    var selectedReactionTarget by remember(snapshot.origin) { mutableStateOf<Pair<String, String>?>(null) }
    var confirmLeaveWhileInVoice by remember(snapshot.origin) { mutableStateOf(false) }
    var composerMode by remember(snapshot.origin) { mutableStateOf<ComposerMode>(ComposerMode.Normal) }
    var highlightedMessageId by remember(snapshot.origin) { mutableStateOf<String?>(null) }
    var newDividerFaded by remember(snapshot.origin, seenBeforeId) { mutableStateOf(false) }

    val maxUploadBytes = snapshot.uploadMaxBytes.toLong().coerceAtLeast(1L)
    val launchPhotoPicker = rememberPhotoPicker(maxBytes = maxUploadBytes, onResult = onAttachResult)
    val launchDocPicker = rememberDocumentPicker(maxBytes = maxUploadBytes, onResult = onAttachResult)

    fun requestBackToLobbies() {
        if (snapshot.inVoice) {
            confirmLeaveWhileInVoice = true
        } else {
            onBackToLobbies()
        }
    }

    PlatformBackHandler {
        when {
            confirmLeaveWhileInVoice -> confirmLeaveWhileInVoice = false
            lightboxAttachment != null -> lightboxAttachment = null
            selectedFileAttachment != null -> selectedFileAttachment = null
            selectedReactionTarget != null -> selectedReactionTarget = null
            selectedMemberId != null -> selectedMemberId = null
            actionSheetMessage != null -> actionSheetMessage = null
            emoteReactionTarget != null -> emoteReactionTarget = null
            showEmotePicker -> showEmotePicker = false
            showAttachSheet -> showAttachSheet = false
            showAudioRouteSheet -> showAudioRouteSheet = false
            showSearchSheet -> {
                showSearchSheet = false
                onClearSearch()
            }
            showMembersSheet -> showMembersSheet = false
            composerMode !is ComposerMode.Normal -> {
                val editing = composerMode as? ComposerMode.Editing
                if (editing != null) onDraftChange(editing.stashedDraft)
                composerMode = ComposerMode.Normal
            }
            else -> requestBackToLobbies()
        }
    }

    val feedItems = remember(snapshot.messages, snapshot.meId, seenBeforeId) {
        buildFeedItems(snapshot.messages, snapshot.meId, seenBeforeId)
    }
    val feedItemsReversed = remember(feedItems) { feedItems.asReversed() }
    val pendingReversed = remember(snapshot.pendingMessages) { snapshot.pendingMessages.asReversed() }
    val emoteMap = remember(snapshot.emotes) {
        snapshot.emotes.associateBy { it.name.lowercase() }.toImmutableMap()
    }
    val memberNamesLower = remember(snapshot.members) {
        snapshot.members.map { it.username.lowercase() }.toSet()
    }

    val hasHistoryRow = snapshot.hasOlder || snapshot.loadingOlder ||
        (snapshot.historyBeginning && feedItems.isNotEmpty())
    val hasMessages = feedItems.isNotEmpty() || snapshot.pendingMessages.isNotEmpty()
    val hasNewDivider = remember(feedItems) { feedItems.any { it is FeedItem.NewDivider } }

    val isNearBottom by remember {
        derivedStateOf {
            listState.firstVisibleItemIndex <= 2
        }
    }
    var lastSeenMessageId by remember(snapshot.origin) { mutableStateOf<String?>(null) }
    var unseenCount by remember(snapshot.origin) { mutableIntStateOf(0) }

    val latestMessageId = snapshot.messages.lastOrNull()?.id
    val latestPendingNonce = snapshot.pendingMessages.lastOrNull()?.nonce

    LaunchedEffect(snapshot.origin) {
        listState.scrollToItem(0)
    }

    LaunchedEffect(isNearBottom, latestMessageId) {
        if (isNearBottom) {
            unseenCount = 0
            lastSeenMessageId = latestMessageId
            if (latestMessageId != null) {
                onMarkSeen(latestMessageId)
            }
        }
    }

    LaunchedEffect(hasNewDivider, isNearBottom) {
        if (hasNewDivider && isNearBottom) {
            delay(4000L)
            newDividerFaded = true
            delay(600L)
            onClearSeenDivider()
        }
    }

    LaunchedEffect(latestMessageId, latestPendingNonce) {
        if (!hasMessages) return@LaunchedEffect
        if (lastSeenMessageId == null) {
            lastSeenMessageId = latestMessageId
            unseenCount = 0
            return@LaunchedEffect
        }
        if (isNearBottom || latestPendingNonce != null) {
            if (listState.firstVisibleItemIndex > 0 || listState.firstVisibleItemScrollOffset > 0) {
                listState.animateScrollToItem(0)
            }
            lastSeenMessageId = latestMessageId
            unseenCount = 0
        } else if (latestMessageId != null && latestMessageId != lastSeenMessageId) {
            unseenCount++
            lastSeenMessageId = latestMessageId
        }
    }

    // Auto-load older messages when the user scrolls to the top of the reversed feed.
    val reachedTop by remember {
        derivedStateOf {
            val total = listState.layoutInfo.totalItemsCount
            val lastVisible = listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
            total > 0 && lastVisible >= total - 1
        }
    }
    LaunchedEffect(reachedTop, snapshot.hasOlder, snapshot.loadingOlder, hasMessages) {
        if (hasMessages && reachedTop && snapshot.hasOlder && !snapshot.loadingOlder) {
            onLoadOlder()
        }
    }

    fun jumpToMessage(targetId: String) {
        val idx = feedItemsReversed.indexOfFirst { it is FeedItem.MessageItem && it.msg.id == targetId }
        if (idx < 0) {
            onShowToast("Message is outside loaded history")
            return
        }
        // Index 0 is "__bottom__", followed by reversed pending messages, then reversed feed items.
        val listIndex = 1 + pendingReversed.size + idx
        coroutineScope.launch {
            listState.animateScrollToItem(listIndex)
            highlightedMessageId = targetId
            delay(1000)
            if (highlightedMessageId == targetId) {
                highlightedMessageId = null
            }
        }
    }

    val lobbyTitle = snapshot.lobbyName
        ?.takeIf { it.isNotBlank() }
        ?: snapshot.origin.removePrefix("https://").removePrefix("http://")
    val lobbyBanner = rememberBannerBitmap(snapshot.origin, snapshot.lobbyIconBlobId)

    Box(modifier = Modifier.fillMaxSize()) {
        // Outer desktop-matching `#1A1C2C` chrome framing the rounded `#0B0E17` page canvas.
        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(LobbyColors.Sheet)
                .statusBarsPadding()
                .navigationBarsPadding()
                .imePadding(),
        ) {
            // Header bar with Lobby banner/mark, live status, Search, and Members pill
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 6.dp, vertical = 7.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                LobbyIconButton(
                    icon = LobbyIcons.ChevronLeft,
                    contentDescription = "Lobbies",
                    onClick = {
                        haptics(HapticKind.TICK)
                        requestBackToLobbies()
                    },
                    size = 44.dp,
                    iconSize = 23.dp,
                )

                val headerShape = RoundedCornerShape(LobbyRadius.Control)
                val showHeaderStatus = snapshot.phase != MobilePhase.CONNECTED
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .height(44.dp)
                        .clip(headerShape)
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = ripple(color = LobbyColors.Accent),
                        ) {
                            haptics(HapticKind.TICK)
                            showMembersSheet = true
                        },
                ) {
                    FullBleedBannerBackdrop(
                        bitmap = lobbyBanner,
                        cornerRadius = LobbyRadius.Control,
                        modifier = Modifier.fillMaxSize(),
                    )
                    Row(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(horizontal = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(1.dp),
                        ) {
                            BannerShadowedText(
                                text = lobbyTitle,
                                style = MaterialTheme.typography.titleMedium,
                                color = LobbyColors.Foreground,
                                maxLines = 1,
                            )
                            if (showHeaderStatus) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(7.dp)
                                            .clip(CircleShape)
                                            .background(phaseColor(snapshot.phase)),
                                    )
                                    BannerShadowedText(
                                        text = if (snapshot.phase == MobilePhase.CONNECTING && snapshot.members.isNotEmpty()) {
                                            "Syncing…"
                                        } else {
                                            snapshot.phaseDetail
                                        },
                                        style = MaterialTheme.typography.labelSmall,
                                        color = LobbyColors.ChromeSecondary,
                                        maxLines = 1,
                                    )
                                }
                            }
                        }
                    }
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .border(1.dp, Color.White.copy(alpha = 0.12f), headerShape),
                    )
                }

                LobbyIconButton(
                    icon = LobbyIcons.Search,
                    contentDescription = "Search messages",
                    onClick = {
                        haptics(HapticKind.TICK)
                        showSearchSheet = true
                    },
                    containerColor = LobbyColors.Elevated,
                    borderColor = LobbyColors.Border,
                    size = 44.dp,
                    iconSize = 19.dp,
                )

                // Members & Lobby settings pill button
                val membersShape = RoundedCornerShape(LobbyRadius.Control)
                Surface(
                    color = LobbyColors.Elevated,
                    shape = membersShape,
                    border = BorderStroke(
                        1.dp,
                        if (snapshot.meDnd) LobbyColors.Danger.copy(alpha = 0.50f) else LobbyColors.Border,
                    ),
                    modifier = Modifier
                        .height(44.dp)
                        .clip(membersShape)
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = ripple(color = LobbyColors.Accent),
                        ) {
                            haptics(HapticKind.TICK)
                            showMembersSheet = true
                        },
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                    ) {
                        Icon(
                            imageVector = if (snapshot.meDnd) LobbyIcons.BellOff else LobbyIcons.Users,
                            contentDescription = "Members",
                            tint = if (snapshot.meDnd) LobbyColors.Danger else LobbyColors.ChromeSecondary,
                            modifier = Modifier.size(18.dp),
                        )
                        Text(
                            text = "${snapshot.members.size}",
                            style = MaterialTheme.typography.labelLarge,
                            color = LobbyColors.Foreground,
                        )
                    }
                }
            }

            // Desktop-style Voice card inset inside the `#1A1C2C` chrome
            if (snapshot.capabilities.voice || snapshot.inVoice) {
                VoiceSection(
                    snapshot = snapshot,
                    speakerphoneOn = speakerphoneOn,
                    audioRouteLabel = audioRouteLabel,
                    availableAudioRoutes = availableAudioRoutes,
                    onJoinVoice = onJoinVoice,
                    onLeaveVoice = onLeaveVoice,
                    onToggleMute = onToggleMute,
                    onToggleDeafen = onToggleDeafen,
                    onToggleSpeakerphone = onToggleSpeakerphone,
                    onOpenAudioRoutes = { showAudioRouteSheet = true },
                    onMemberClick = { member -> selectedMemberId = member.id },
                )
            }

            // All-4-corners rounded `#0B0E17` Page Surface matching desktop `Surface::Page`
            Surface(
                color = LobbyColors.Background,
                shape = RoundedCornerShape(LobbyRadius.Page),
                border = BorderStroke(1.dp, LobbyColors.Border),
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .padding(horizontal = 6.dp),
            ) {
                Box(modifier = Modifier.fillMaxSize()) {
                    Column(modifier = Modifier.fillMaxSize()) {
                        if (voiceNotice != null) {
                            NoticeBanner(
                                text = voiceNotice,
                                actionLabel = "Dismiss",
                                danger = true,
                                onAction = onDismissVoiceNotice,
                            )
                        }

                        if (snapshot.needsAuthReason != null || snapshot.phase == MobilePhase.NEEDS_AUTH) {
                            NoticeBanner(
                                text = snapshot.needsAuthReason ?: "Session expired. Sign in again.",
                                actionLabel = "Sign in again",
                                danger = true,
                                onAction = onSignInAgain,
                            )
                        } else if (snapshot.phase == MobilePhase.PROTOCOL_MISMATCH) {
                            NoticeBanner(
                                text = snapshot.phaseDetail.ifBlank { "App update required for this Lobby." },
                                actionLabel = null,
                                danger = true,
                                onAction = {},
                            )
                        } else if (snapshot.phase == MobilePhase.SESSION_REPLACED) {
                            NoticeBanner(
                                text = snapshot.phaseDetail.ifBlank { "Signed in on another device." },
                                actionLabel = "Reconnect",
                                danger = false,
                                onAction = onRetry,
                            )
                        } else if (
                            snapshot.phase == MobilePhase.OFFLINE ||
                            snapshot.phase == MobilePhase.UNAVAILABLE ||
                            snapshot.phase == MobilePhase.RECONNECTING
                        ) {
                            NoticeBanner(
                                text = snapshot.phaseDetail,
                                actionLabel = "Retry",
                                danger = false,
                                onAction = onRetry,
                            )
                        }

                        snapshot.lastIssue?.takeIf { it != dismissedIssue }?.let { issue ->
                            NoticeBanner(
                                text = issue,
                                actionLabel = "Dismiss",
                                danger = true,
                                onAction = { dismissedIssue = issue },
                            )
                        }

                        if (snapshot.accessRequests.isNotEmpty()) {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .background(LobbyColors.VoiceCard)
                                    .padding(horizontal = 14.dp, vertical = 12.dp),
                                verticalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Text(
                                    text = "Ask to Join (${snapshot.accessRequests.size})",
                                    style = MaterialTheme.typography.labelLarge,
                                    color = LobbyColors.Accent,
                                )
                                snapshot.accessRequests.forEach { req ->
                                    AccessRequestRow(
                                        req = req,
                                        onVouch = {
                                            haptics(HapticKind.CONFIRM)
                                            onVouch(it)
                                        },
                                        onDecline = {
                                            haptics(HapticKind.TICK)
                                            onDecline(it)
                                        },
                                    )
                                }
                            }
                            HorizontalDivider(color = LobbyColors.Border)
                        }

                        // Message Feed (bottom-anchored so Voice card expansion, banners, and IME
                        // never push the latest messages below the viewport)
                        if (!hasMessages) {
                            Box(
                                modifier = Modifier
                                    .weight(1f)
                                    .fillMaxWidth()
                                    .padding(horizontal = 24.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Column(
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    when (val history = snapshot.historyStatus) {
                                        MobileHistoryStatus.Loading -> {
                                            CircularProgressIndicator(
                                                modifier = Modifier.size(22.dp),
                                                strokeWidth = 2.dp,
                                                color = LobbyColors.Accent,
                                            )
                                            Text(
                                                text = "Loading Messages…",
                                                style = MaterialTheme.typography.bodyMedium,
                                                color = LobbyColors.MutedForeground,
                                                textAlign = TextAlign.Center,
                                            )
                                        }
                                        is MobileHistoryStatus.Failed -> {
                                            Text(
                                                text = "Could not load Messages",
                                                style = MaterialTheme.typography.titleMedium,
                                                color = LobbyColors.Foreground,
                                                textAlign = TextAlign.Center,
                                            )
                                            Text(
                                                text = history.reason,
                                                style = MaterialTheme.typography.bodySmall,
                                                color = LobbyColors.DangerText,
                                                textAlign = TextAlign.Center,
                                            )
                                            TextButton(onClick = onRetry) {
                                                Text("Retry", color = LobbyColors.Accent)
                                            }
                                        }
                                        MobileHistoryStatus.NotLoaded,
                                        MobileHistoryStatus.Loaded -> {
                                            Text(
                                                text = if (snapshot.phase == MobilePhase.CONNECTED) {
                                                    "Welcome to $lobbyTitle"
                                                } else {
                                                    snapshot.phaseDetail
                                                },
                                                style = MaterialTheme.typography.titleMedium,
                                                color = LobbyColors.Foreground,
                                                textAlign = TextAlign.Center,
                                            )
                                            if (snapshot.phase == MobilePhase.CONNECTED) {
                                                Text(
                                                    text = if (snapshot.capabilities.voice) {
                                                        "Quiet in here. Send a message, drop a photo, or hop into Voice."
                                                    } else {
                                                        "Quiet in here. Send a message or drop a photo."
                                                    },
                                                    style = MaterialTheme.typography.bodyMedium,
                                                    color = LobbyColors.MutedForeground,
                                                    textAlign = TextAlign.Center,
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            LazyColumn(
                                state = listState,
                                reverseLayout = true,
                                modifier = Modifier
                                    .weight(1f)
                                    .fillMaxWidth(),
                                contentPadding = PaddingValues(
                                    start = 12.dp,
                                    end = 12.dp,
                                    top = 12.dp,
                                    bottom = if (snapshot.typingLine != null) 32.dp else 12.dp,
                                ),
                            ) {
                                item(key = "__bottom__") {
                                    Spacer(Modifier.height(4.dp))
                                }

                                items(pendingReversed, key = { "pending_${it.nonce}" }) { pending ->
                                    val pendingLabel = if (pending.queued) "queued" else "sending…"
                                    val hasImageLoader = LocalLobbyImageLoader.current != null
                                    val hasPendingAttachments = pending.attachments.isNotEmpty()
                                    val inlinePendingMeta = remember(
                                        pending.content,
                                        emoteMap,
                                        hasImageLoader,
                                        hasPendingAttachments,
                                    ) {
                                        canInlineMessageMeta(
                                            content = pending.content,
                                            emoteMap = emoteMap,
                                            hasImageLoader = hasImageLoader,
                                            hasAttachments = hasPendingAttachments,
                                        )
                                    }
                                    val pendingReserveWidth = if (inlinePendingMeta) {
                                        rememberMetaReserveWidth(edited = false, timeLabel = pendingLabel)
                                    } else {
                                        null
                                    }
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(top = 5.dp),
                                        horizontalArrangement = Arrangement.End,
                                    ) {
                                        Surface(
                                            color = LobbyColors.OwnMessage.copy(alpha = 0.55f),
                                            shape = RoundedCornerShape(LobbyRadius.Chat),
                                            border = BorderStroke(1.dp, LobbyColors.OwnBubbleBorder),
                                            modifier = Modifier.widthIn(max = 320.dp),
                                        ) {
                                            Box(
                                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                                            ) {
                                                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                                    val pendingReplyAuthor = pending.replyAuthor
                                                    val pendingReplyPreview = pending.replyPreview
                                                    if (pendingReplyAuthor != null && pendingReplyPreview != null) {
                                                        ReplyQuotePill(
                                                            author = pendingReplyAuthor,
                                                            preview = pendingReplyPreview,
                                                            deleted = false,
                                                            isMe = true,
                                                            emoteMap = emoteMap,
                                                            onClick = null,
                                                        )
                                                    }
                                                    if (pending.content.isNotEmpty()) {
                                                        FormattedMessageBody(
                                                            content = pending.content,
                                                            isMe = true,
                                                            emoteMap = emoteMap,
                                                            memberNamesLower = memberNamesLower,
                                                            textAlpha = 0.78f,
                                                            inlineMetaReserveWidth = pendingReserveWidth,
                                                        )
                                                    }
                                                    if (pending.attachments.isNotEmpty()) {
                                                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                                            pending.attachments.forEach { att ->
                                                                Row(
                                                                    modifier = Modifier
                                                                        .fillMaxWidth()
                                                                        .clip(RoundedCornerShape(LobbyRadius.Control))
                                                                        .background(Color(0x26000000))
                                                                        .padding(horizontal = 10.dp, vertical = 7.dp),
                                                                    verticalAlignment = Alignment.CenterVertically,
                                                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                                                ) {
                                                                    Icon(
                                                                        imageVector = LobbyIcons.File,
                                                                        contentDescription = null,
                                                                        tint = LobbyColors.ChromeSecondary,
                                                                        modifier = Modifier.size(16.dp),
                                                                    )
                                                                    Text(
                                                                        text = att.name,
                                                                        style = MaterialTheme.typography.labelMedium,
                                                                        color = LobbyColors.Foreground.copy(alpha = 0.85f),
                                                                        maxLines = 1,
                                                                        overflow = TextOverflow.Ellipsis,
                                                                        modifier = Modifier.weight(1f),
                                                                    )
                                                                    Text(
                                                                        text = formatByteSize(att.size.toLong()),
                                                                        style = MaterialTheme.typography.labelSmall,
                                                                        color = LobbyColors.OwnMeta,
                                                                    )
                                                                }
                                                            }
                                                        }
                                                    }
                                                    if (!inlinePendingMeta) {
                                                        Text(
                                                            text = pendingLabel,
                                                            style = MaterialTheme.typography.labelSmall,
                                                            color = LobbyColors.OwnMeta,
                                                            modifier = Modifier.align(Alignment.End),
                                                        )
                                                    }
                                                }
                                                if (inlinePendingMeta) {
                                                    Text(
                                                        text = pendingLabel,
                                                        style = MaterialTheme.typography.labelSmall,
                                                        color = LobbyColors.OwnMeta,
                                                        modifier = Modifier
                                                            .align(Alignment.BottomEnd)
                                                            .padding(bottom = 1.dp),
                                                    )
                                                }
                                            }
                                        }
                                    }
                                }

                                items(feedItemsReversed, key = { it.key }) { item ->
                                    when (item) {
                                        is FeedItem.DayDivider -> DayDividerRow(label = item.label)
                                        is FeedItem.NewDivider -> NewDividerRow(faded = newDividerFaded)
                                        is FeedItem.MessageItem -> MessageBubbleRow(
                                            origin = snapshot.origin,
                                            item = item,
                                            emoteMap = emoteMap,
                                            memberNamesLower = memberNamesLower,
                                            highlighted = highlightedMessageId == item.msg.id,
                                            onOpenImage = { lightboxAttachment = it },
                                            onOpenFile = { selectedFileAttachment = it },
                                            onSwipeReply = {
                                                composerMode = ComposerMode.Replying(item.msg)
                                            },
                                            onLongPress = {
                                                haptics(HapticKind.LONG_PRESS)
                                                actionSheetMessage = item.msg
                                            },
                                            onToggleReaction = { emoji, reacted ->
                                                haptics(HapticKind.TICK)
                                                onToggleReaction(item.msg.id, emoji, reacted)
                                            },
                                            onLongPressReaction = { reaction ->
                                                haptics(HapticKind.LONG_PRESS)
                                                selectedReactionTarget = item.msg.id to reaction.emoji
                                            },
                                            onJumpToReply = { targetId -> jumpToMessage(targetId) },
                                        )
                                    }
                                }

                                if (hasHistoryRow) {
                                    item(key = "__history__") {
                                        HistoryRow(
                                            loading = snapshot.loadingOlder,
                                            hasOlder = snapshot.hasOlder,
                                            onLoadOlder = onLoadOlder,
                                        )
                                    }
                                }
                            }
                        }
                    }

                    // Floating typing indicator at foot of page (matching desktop `feed/mod.rs`)
                    androidx.compose.animation.AnimatedVisibility(
                        visible = snapshot.typingLine != null,
                        enter = fadeIn(tween(150)) + slideInVertically(tween(180)) { it / 2 },
                        exit = fadeOut(tween(120)) + slideOutVertically(tween(120)) { it / 2 },
                        modifier = Modifier
                            .align(Alignment.BottomStart)
                            .padding(horizontal = 14.dp, vertical = 6.dp),
                    ) {
                        snapshot.typingLine?.let { line ->
                            TypingIndicatorPill(text = line)
                        }
                    }

                    // Floating "Jump to latest" / "N new messages" pill when scrolled up
                    androidx.compose.animation.AnimatedVisibility(
                        visible = !isNearBottom && hasMessages,
                        enter = fadeIn(tween(160)) + slideInVertically(tween(200)) { it / 2 },
                        exit = fadeOut(tween(120)) + slideOutVertically(tween(120)) { it / 2 },
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .padding(bottom = 12.dp),
                    ) {
                        val pillShape = RoundedCornerShape(LobbyRadius.Pill)
                        Surface(
                            color = if (unseenCount > 0) LobbyColors.Primary else LobbyColors.Elevated,
                            shape = pillShape,
                            border = BorderStroke(
                                1.dp,
                                if (unseenCount > 0) Color.White.copy(alpha = 0.16f) else LobbyColors.InputBorder,
                            ),
                            shadowElevation = 6.dp,
                            modifier = Modifier
                                .clip(pillShape)
                                .clickable {
                                    haptics(HapticKind.TICK)
                                    unseenCount = 0
                                    coroutineScope.launch {
                                        listState.animateScrollToItem(0)
                                    }
                                },
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Icon(
                                    imageVector = LobbyIcons.ArrowDown,
                                    contentDescription = null,
                                    tint = LobbyColors.Foreground,
                                    modifier = Modifier.size(15.dp),
                                )
                                Text(
                                    text = if (unseenCount > 0) {
                                        val countLabel = if (unseenCount > 99) "99+" else "$unseenCount"
                                        "$countLabel New ${if (unseenCount == 1) "Message" else "Messages"}"
                                    } else {
                                        "Jump to latest"
                                    },
                                    style = MaterialTheme.typography.labelMedium,
                                    color = LobbyColors.Foreground,
                                )
                            }
                        }
                    }
                }
            }

            // Lobby Composer Dock with Reply/Edit bar, Draft attachments strip, and @/: suggestions
            ComposerDock(
                origin = snapshot.origin,
                draft = draft,
                mode = composerMode,
                draftAttachments = snapshot.draftAttachments,
                members = snapshot.members,
                emotes = snapshot.emotes,
                emoteMap = emoteMap,
                emotes7tvEnabled = snapshot.capabilities.emotes7tv,
                placeholder = when {
                    composerMode is ComposerMode.Editing -> "Edit Message…"
                    snapshot.phase == MobilePhase.OFFLINE || snapshot.phase == MobilePhase.RECONNECTING ->
                        "Offline — Messages will queue"
                    else -> "Message $lobbyTitle"
                },
                onDraftChange = onDraftChange,
                onCancelMode = {
                    val editing = composerMode as? ComposerMode.Editing
                    if (editing != null) onDraftChange(editing.stashedDraft)
                    composerMode = ComposerMode.Normal
                },
                onAttachClick = {
                    haptics(HapticKind.TICK)
                    showAttachSheet = true
                },
                onEmoteClick = {
                    haptics(HapticKind.TICK)
                    showEmotePicker = true
                },
                onRetryAttachment = onRetryAttachment,
                onRemoveAttachment = onRemoveAttachment,
                onSend = {
                    when (val mode = composerMode) {
                        is ComposerMode.Editing -> {
                            if (draft.isNotBlank()) {
                                haptics(HapticKind.CONFIRM)
                                onEditMessage(mode.message.id, draft)
                                onDraftChange(mode.stashedDraft)
                                composerMode = ComposerMode.Normal
                            }
                        }
                        is ComposerMode.Replying -> {
                            if (draft.isNotBlank() || snapshot.draftAttachments.isNotEmpty()) {
                                haptics(HapticKind.CONFIRM)
                                onSendMessage(draft, mode.message.id)
                                composerMode = ComposerMode.Normal
                            }
                        }
                        ComposerMode.Normal -> {
                            if (draft.isNotBlank() || snapshot.draftAttachments.isNotEmpty()) {
                                haptics(HapticKind.CONFIRM)
                                onSendMessage(draft, null)
                            }
                        }
                    }
                },
            )
        }

        // Full-screen Telephoto pinch-to-zoom image attachment lightbox with Share & Save
        lightboxAttachment?.let { att ->
            ImageLightboxOverlay(
                origin = snapshot.origin,
                attachment = att,
                onShare = { onShareAttachment(att) },
                onSave = { onSaveAttachment(att) },
                onDismiss = { lightboxAttachment = null },
            )
        }
    }

    actionSheetMessage?.let { msg ->
        MessageActionsSheet(
            message = msg,
            isMe = msg.authorId == snapshot.meId,
            onDismiss = { actionSheetMessage = null },
            onReact = { emoji, reacted -> onToggleReaction(msg.id, emoji, reacted) },
            onOpenEmoteReactionPicker = { emoteReactionTarget = msg },
            onReply = { composerMode = ComposerMode.Replying(msg) },
            onCopy = {
                copyTextToClipboard("Lobby Message", msg.content)
                onShowToast("Copied Message")
            },
            onEdit = {
                composerMode = ComposerMode.Editing(msg, stashedDraft = draft)
                onDraftChange(msg.content)
            },
            onDelete = { confirmDeleteMessage = msg },
        )
    }

    confirmDeleteMessage?.let { msg ->
        AlertDialog(
            onDismissRequest = { confirmDeleteMessage = null },
            containerColor = LobbyColors.Popover,
            titleContentColor = LobbyColors.Foreground,
            textContentColor = LobbyColors.ChromeSecondary,
            shape = RoundedCornerShape(LobbyRadius.Overlay),
            title = { Text("Delete Message?", style = MaterialTheme.typography.titleMedium) },
            text = {
                Text(
                    text = "This removes the Message for everyone in this Lobby.",
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmDeleteMessage = null
                        haptics(HapticKind.CONFIRM)
                        onDeleteMessage(msg.id)
                    },
                ) {
                    Text("Delete", color = LobbyColors.Danger)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmDeleteMessage = null }) {
                    Text("Cancel", color = LobbyColors.ChromeSecondary)
                }
            },
        )
    }

    if (confirmLeaveWhileInVoice) {
        AlertDialog(
            onDismissRequest = { confirmLeaveWhileInVoice = false },
            containerColor = LobbyColors.Popover,
            titleContentColor = LobbyColors.Foreground,
            textContentColor = LobbyColors.ChromeSecondary,
            shape = RoundedCornerShape(LobbyRadius.Overlay),
            title = { Text("Leave Voice?", style = MaterialTheme.typography.titleMedium) },
            text = {
                Text(
                    text = "Going back to Lobbies will disconnect you from Voice.",
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmLeaveWhileInVoice = false
                        haptics(HapticKind.CONFIRM)
                        onBackToLobbies()
                    },
                ) {
                    Text("Leave Voice", color = LobbyColors.Danger)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmLeaveWhileInVoice = false }) {
                    Text("Stay", color = LobbyColors.ChromeSecondary)
                }
            },
        )
    }

    emoteReactionTarget?.let { msg ->
        val activeEmojis = remember(msg.reactions) {
            msg.reactions.filter { it.reacted }.map { it.emoji }.toSet()
        }
        UnifiedEmotePickerSheet(
            title = "React",
            emotes = snapshot.emotes,
            emotes7tvEnabled = snapshot.capabilities.emotes7tv,
            activeEmojis = activeEmojis,
            sevenTvResults = sevenTvResults,
            sevenTvLoading = sevenTvLoading,
            sevenTvError = sevenTvError,
            sevenTvSetName = sevenTvSetName,
            onPickUnicode = { emoji ->
                val reacted = msg.reactions.any { it.emoji == emoji && it.reacted }
                onToggleReaction(msg.id, emoji, reacted)
            },
            onPickEmote = { emote ->
                val key = "7tv:${emote.sevenTvId}"
                val reacted = msg.reactions.any { it.emoji == key && it.reacted }
                onToggleReaction(msg.id, key, reacted)
            },
            onSearchSevenTv = onSearchSevenTv,
            onAddSevenTvEmote = onAddSevenTvEmote,
            onRemoveEmote = onRemoveEmote,
            onDismiss = { emoteReactionTarget = null },
        )
    }

    if (showEmotePicker) {
        UnifiedEmotePickerSheet(
            title = if (snapshot.capabilities.emotes7tv) "Emoji & emotes" else "Emoji",
            emotes = snapshot.emotes,
            emotes7tvEnabled = snapshot.capabilities.emotes7tv,
            sevenTvResults = sevenTvResults,
            sevenTvLoading = sevenTvLoading,
            sevenTvError = sevenTvError,
            sevenTvSetName = sevenTvSetName,
            onPickUnicode = { emoji ->
                onDraftChange("$draft$emoji")
            },
            onPickEmote = { emote ->
                val sep = if (draft.isNotEmpty() && !draft.last().isWhitespace()) " " else ""
                onDraftChange("$draft$sep:${emote.name}: ")
            },
            onSearchSevenTv = onSearchSevenTv,
            onAddSevenTvEmote = onAddSevenTvEmote,
            onRemoveEmote = onRemoveEmote,
            onDismiss = { showEmotePicker = false },
        )
    }

    if (showAttachSheet) {
        AttachmentSourceSheet(
            onPickPhoto = launchPhotoPicker,
            onPickDocument = launchDocPicker,
            onDismiss = { showAttachSheet = false },
        )
    }

    if (showAudioRouteSheet) {
        AudioRouteSheet(
            routes = availableAudioRoutes,
            onSelect = onSelectAudioRoute,
            onDismiss = { showAudioRouteSheet = false },
        )
    }

    if (showMembersSheet) {
        MembersAndSettingsSheet(
            snapshot = snapshot,
            notificationLevel = notificationLevel,
            voiceSettings = voiceSettings,
            onDismiss = { showMembersSheet = false },
            onMemberClick = { member -> selectedMemberId = member.id },
            onSetNotificationLevel = onSetNotificationLevel,
            onUpdateVoiceSettings = onUpdateVoiceSettings,
            onSetDnd = onSetDnd,
            onRename = onRename,
            onUploadProfileBanner = onUploadProfileBanner,
            onRemoveProfileBanner = onRemoveProfileBanner,
            onUploadLobbyBanner = onUploadLobbyBanner,
            onRemoveLobbyBanner = onRemoveLobbyBanner,
            onSignOut = onSignOut,
            onLeaveLobby = onLeaveLobby,
            onHandOverAndLeave = onHandOverAndLeave,
            onShowToast = onShowToast,
        )
    }

    selectedMemberId?.let { id ->
        val member = snapshot.members.find { it.id == id }
        if (member != null) {
            MemberCardSheet(
                origin = snapshot.origin,
                member = member,
                isMe = member.id == snapshot.meId,
                meIsOwner = snapshot.meIsOwner,
                ownerActing = snapshot.ownerActing,
                voiceEnabled = snapshot.capabilities.voice,
                onSetVolume = { vol -> onSetMemberVolume(member.id, vol) },
                onMakeOwner = { onMakeOwner(member.id) },
                onRemoveMember = {
                    onRemoveMember(member.id)
                    selectedMemberId = null
                },
                onDismiss = { selectedMemberId = null },
            )
        } else {
            selectedMemberId = null
        }
    }

    selectedReactionTarget?.let { (messageId, emoji) ->
        val reaction = snapshot.messages
            .find { it.id == messageId }
            ?.reactions
            ?.find { it.emoji == emoji }
        if (reaction != null) {
            ReactionReactorsSheet(
                reaction = reaction,
                onToggle = { onToggleReaction(messageId, reaction.emoji, reaction.reacted) },
                onDismiss = { selectedReactionTarget = null },
            )
        } else {
            selectedReactionTarget = null
        }
    }

    selectedFileAttachment?.let { att ->
        AttachmentActionSheet(
            attachment = att,
            onSave = { onSaveAttachment(att) },
            onShare = { onShareAttachment(att) },
            onDismiss = { selectedFileAttachment = null },
        )
    }

    if (showSearchSheet) {
        SearchMessagesSheet(
            snapshot = snapshot,
            onSearch = onSearch,
            onSearchMore = onSearchMore,
            onJumpToMessage = { id -> jumpToMessage(id) },
            onDismiss = {
                showSearchSheet = false
                onClearSearch()
            },
        )
    }
}

@Composable
private fun HistoryRow(
    loading: Boolean,
    hasOlder: Boolean,
    onLoadOlder: () -> Unit,
) {
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(bottom = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        when {
            loading -> {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.padding(vertical = 8.dp),
                ) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(14.dp),
                        strokeWidth = 2.dp,
                        color = LobbyColors.MutedForeground,
                    )
                    Text(
                        text = "Loading older Messages…",
                        style = MaterialTheme.typography.labelSmall,
                        color = LobbyColors.MutedForeground,
                    )
                }
            }
            hasOlder -> {
                val shape = RoundedCornerShape(LobbyRadius.Control)
                Surface(
                    color = LobbyColors.Elevated,
                    shape = shape,
                    border = BorderStroke(1.dp, LobbyColors.Border),
                    modifier = Modifier
                        .heightIn(min = 40.dp)
                        .clip(shape)
                        .clickable(onClick = onLoadOlder),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = LobbyIcons.ArrowUp,
                            contentDescription = null,
                            tint = LobbyColors.ChromeSecondary,
                            modifier = Modifier.size(14.dp),
                        )
                        Text(
                            text = "Load older Messages",
                            style = MaterialTheme.typography.labelMedium,
                            color = LobbyColors.ChromeSecondary,
                        )
                    }
                }
            }
            else -> {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier.padding(vertical = 8.dp),
                ) {
                    Icon(
                        imageVector = LobbyIcons.Flag,
                        contentDescription = null,
                        tint = LobbyColors.MutedForeground,
                        modifier = Modifier.size(13.dp),
                    )
                    Text(
                        text = "Beginning of Message history",
                        style = MaterialTheme.typography.labelSmall,
                        color = LobbyColors.MutedForeground,
                    )
                }
            }
        }
    }
}

@Composable
private fun TypingIndicatorPill(text: String) {
    val transition = rememberInfiniteTransition(label = "typingDots")
    Surface(
        color = LobbyColors.Background.copy(alpha = 0.92f),
        shape = RoundedCornerShape(LobbyRadius.Pill),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                for (i in 0 until 3) {
                    val alpha by transition.animateFloat(
                        initialValue = 0.25f,
                        targetValue = 1f,
                        animationSpec = infiniteRepeatable(
                            animation = tween(durationMillis = 520, delayMillis = i * 140),
                            repeatMode = RepeatMode.Reverse,
                        ),
                        label = "dot$i",
                    )
                    Box(
                        modifier = Modifier
                            .size(5.dp)
                            .alpha(alpha)
                            .clip(CircleShape)
                            .background(LobbyColors.Accent),
                    )
                }
            }
            Text(
                text = text,
                style = MaterialTheme.typography.labelSmall,
                color = LobbyColors.MutedForeground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun DayDividerRow(label: String) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        HorizontalDivider(modifier = Modifier.weight(1f), color = LobbyColors.Border)
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = LobbyColors.MutedForeground,
        )
        HorizontalDivider(modifier = Modifier.weight(1f), color = LobbyColors.Border)
    }
}

@Composable
private fun NewDividerRow(faded: Boolean) {
    val lineColor by animateColorAsState(
        targetValue = if (faded) LobbyColors.Border else LobbyColors.Danger.copy(alpha = 0.70f),
        animationSpec = tween(420),
        label = "newDividerLine",
    )
    val pillBg by animateColorAsState(
        targetValue = if (faded) LobbyColors.Elevated else LobbyColors.Danger,
        animationSpec = tween(420),
        label = "newDividerBg",
    )
    val textColor by animateColorAsState(
        targetValue = if (faded) LobbyColors.MutedForeground else LobbyColors.Foreground,
        animationSpec = tween(420),
        label = "newDividerText",
    )
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        HorizontalDivider(modifier = Modifier.weight(1f), color = lineColor)
        Surface(
            color = pillBg,
            shape = RoundedCornerShape(LobbyRadius.Pill),
        ) {
            Text(
                text = "New",
                style = MaterialTheme.typography.labelSmall,
                fontWeight = FontWeight.SemiBold,
                color = textColor,
                modifier = Modifier.padding(horizontal = 9.dp, vertical = 2.dp),
            )
        }
        HorizontalDivider(modifier = Modifier.weight(1f), color = lineColor)
    }
}

@OptIn(ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
private fun MessageBubbleRow(
    origin: String,
    item: FeedItem.MessageItem,
    emoteMap: ImmutableMap<String, MobileEmote>,
    memberNamesLower: Set<String>,
    highlighted: Boolean,
    onOpenImage: (MobileAttachment) -> Unit,
    onOpenFile: (MobileAttachment) -> Unit,
    onSwipeReply: () -> Unit,
    onLongPress: () -> Unit,
    onToggleReaction: (emoji: String, reacted: Boolean) -> Unit,
    onLongPressReaction: (MobileReaction) -> Unit,
    onJumpToReply: (String) -> Unit,
) {
    val msg = item.msg
    val haptics = rememberHaptics()
    val scope = rememberCoroutineScope()
    val density = LocalDensity.current
    val swipeThresholdPx = with(density) { 56.dp.toPx() }
    val swipeMaxPx = with(density) { 78.dp.toPx() }
    val dragOffset = remember { Animatable(0f) }
    var triggeredSwipeHaptic by remember { mutableStateOf(false) }

    val topSpace = when {
        item.afterDivider -> 4.dp
        item.firstInGroup -> 14.dp
        else -> 5.dp
    }

    val authorBanner = if (!item.isMe && item.firstInGroup) {
        rememberBannerBitmap(origin, msg.authorAvatarBlobId)
    } else {
        null
    }

    val shape = if (item.isMe) {
        RoundedCornerShape(
            topStart = LobbyRadius.Chat,
            bottomStart = LobbyRadius.Chat,
            topEnd = if (item.firstInGroup) LobbyRadius.Chat else LobbyRadius.Joined,
            bottomEnd = if (item.lastInGroup) LobbyRadius.Chat else LobbyRadius.Joined,
        )
    } else {
        RoundedCornerShape(
            topStart = if (item.firstInGroup) LobbyRadius.Chat else LobbyRadius.Joined,
            bottomStart = if (item.lastInGroup) LobbyRadius.Chat else LobbyRadius.Joined,
            topEnd = LobbyRadius.Chat,
            bottomEnd = LobbyRadius.Chat,
        )
    }

    val bubbleBg = if (item.isMe) LobbyColors.OwnMessage else LobbyColors.OtherMessage
    val bubbleBorder = if (item.isMe) LobbyColors.OwnBubbleBorder else LobbyColors.BubbleBorder
    val metaColor = if (item.isMe) LobbyColors.OwnMeta else LobbyColors.MutedForeground
    val rowBg by animateColorAsState(
        targetValue = if (highlighted) LobbyColors.JumpHighlight else Color.Transparent,
        animationSpec = tween(320),
        label = "msgRowBg",
    )

    // Keep the top spacing inside a single root layout node so `LazyColumn(reverseLayout = true)`
    // always places it above the bubble rather than flipping a sibling Spacer below it.
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = topSpace)
            .background(rowBg, RoundedCornerShape(LobbyRadius.Chat))
            .pointerInput(msg.id) {
                detectHorizontalDragGestures(
                    onDragStart = { triggeredSwipeHaptic = false },
                    onHorizontalDrag = { _, dragAmount ->
                        val next = (dragOffset.value + dragAmount).coerceIn(0f, swipeMaxPx)
                        if (next >= swipeThresholdPx && !triggeredSwipeHaptic) {
                            triggeredSwipeHaptic = true
                            haptics(HapticKind.TICK)
                        }
                        scope.launch { dragOffset.snapTo(next) }
                    },
                    onDragEnd = {
                        val shouldReply = dragOffset.value >= swipeThresholdPx
                        scope.launch {
                            dragOffset.animateTo(
                                0f,
                                animationSpec = spring(
                                    dampingRatio = Spring.DampingRatioMediumBouncy,
                                    stiffness = Spring.StiffnessMedium,
                                ),
                            )
                        }
                        if (shouldReply) onSwipeReply()
                    },
                    onDragCancel = {
                        scope.launch { dragOffset.animateTo(0f) }
                    },
                )
            },
    ) {
        // Revealed reply icon when swiping right
        val replyProgress = (dragOffset.value / swipeThresholdPx).coerceIn(0f, 1f)
        if (replyProgress > 0.05f) {
            Box(
                modifier = Modifier
                    .align(Alignment.CenterStart)
                    .padding(start = 8.dp)
                    .size(34.dp)
                    .alpha(replyProgress)
                    .clip(CircleShape)
                    .background(
                        if (replyProgress >= 1f) LobbyColors.AccentSubtle else LobbyColors.Elevated,
                    ),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = LobbyIcons.Reply,
                    contentDescription = "Reply",
                    tint = if (replyProgress >= 1f) LobbyColors.Accent else LobbyColors.ChromeSecondary,
                    modifier = Modifier.size(18.dp),
                )
            }
        }

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .offset { IntOffset(dragOffset.value.roundToInt(), 0) },
            horizontalAlignment = if (item.isMe) Alignment.End else Alignment.Start,
            verticalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            if (!item.isMe && item.firstInGroup) {
                val pillShape = RoundedCornerShape(LobbyRadius.Control)
                Box(
                    modifier = Modifier
                        .height(24.dp)
                        .widthIn(min = 134.dp, max = 260.dp)
                        .clip(pillShape),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    FullBleedBannerBackdrop(
                        bitmap = authorBanner,
                        cornerRadius = LobbyRadius.Control,
                        dimmed = msg.authorDeactivated,
                        modifier = Modifier.matchParentSize(),
                    )
                    BannerShadowedText(
                        text = msg.authorName,
                        style = MaterialTheme.typography.labelMedium,
                        color = if (msg.authorDeactivated) LobbyColors.MutedForeground else LobbyColors.Foreground,
                        fontWeight = FontWeight.SemiBold,
                        shadowed = !msg.authorDeactivated,
                        modifier = Modifier.padding(horizontal = 9.dp),
                    )
                    Box(
                        modifier = Modifier
                            .matchParentSize()
                            .border(1.dp, Color.White.copy(alpha = 0.12f), pillShape),
                    )
                }
            }

            val hasImageLoader = LocalLobbyImageLoader.current != null
            val hasAttachments = msg.attachments.isNotEmpty() || msg.attachmentCount > 0u
            val inlineMeta = remember(msg.content, emoteMap, hasImageLoader, hasAttachments) {
                canInlineMessageMeta(
                    content = msg.content,
                    emoteMap = emoteMap,
                    hasImageLoader = hasImageLoader,
                    hasAttachments = hasAttachments,
                )
            }
            val metaReserveWidth = if (inlineMeta) {
                rememberMetaReserveWidth(edited = msg.edited, timeLabel = msg.timeLabel)
            } else {
                null
            }

            Surface(
                color = bubbleBg,
                shape = shape,
                border = BorderStroke(1.dp, bubbleBorder),
                modifier = Modifier.widthIn(min = 76.dp, max = 332.dp),
            ) {
                Box(
                    modifier = Modifier
                        .combinedClickable(
                            onClick = {},
                            onLongClick = onLongPress,
                        )
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                ) {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        val replyAuthor = msg.replyAuthor
                        val replyPreview = msg.replyPreview
                        if (replyAuthor != null && replyPreview != null) {
                            ReplyQuotePill(
                                author = replyAuthor,
                                preview = replyPreview,
                                deleted = msg.replyDeleted,
                                isMe = item.isMe,
                                emoteMap = emoteMap,
                                onClick = msg.replyToId?.takeIf { !msg.replyDeleted }?.let { id ->
                                    {
                                        haptics(HapticKind.TICK)
                                        onJumpToReply(id)
                                    }
                                },
                            )
                        }

                        if (msg.content.isNotEmpty()) {
                            FormattedMessageBody(
                                content = msg.content,
                                isMe = item.isMe,
                                emoteMap = emoteMap,
                                memberNamesLower = memberNamesLower,
                                inlineMetaReserveWidth = metaReserveWidth,
                            )
                        }

                        if (msg.attachments.isNotEmpty()) {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                msg.attachments.forEach { att ->
                                    AttachmentCard(
                                        origin = origin,
                                        attachment = att,
                                        isMe = item.isMe,
                                        onOpenImage = { onOpenImage(att) },
                                        onOpenFile = { onOpenFile(att) },
                                    )
                                }
                            }
                        } else if (msg.attachmentCount > 0u) {
                            Text(
                                text = "${msg.attachmentCount} attachment${if (msg.attachmentCount == 1u) "" else "s"}",
                                style = MaterialTheme.typography.labelMedium,
                                color = if (item.isMe) LobbyColors.ChromeSecondary else LobbyColors.Accent,
                            )
                        }

                        if (!inlineMeta) {
                            MessageMetaRow(
                                edited = msg.edited,
                                timeLabel = msg.timeLabel,
                                color = metaColor,
                                modifier = Modifier.align(Alignment.End),
                            )
                        }
                    }

                    if (inlineMeta) {
                        MessageMetaRow(
                            edited = msg.edited,
                            timeLabel = msg.timeLabel,
                            color = metaColor,
                            modifier = Modifier
                                .align(Alignment.BottomEnd)
                                .padding(bottom = 1.dp),
                        )
                    }
                }
            }

            // Reaction pills matching desktop `feed/mod.rs`
            if (msg.reactions.isNotEmpty()) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                    verticalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    msg.reactions.forEach { reaction ->
                        ReactionChip(
                            reaction = reaction,
                            onClick = { onToggleReaction(reaction.emoji, reaction.reacted) },
                            onLongClick = { onLongPressReaction(reaction) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun MessageMetaRow(
    edited: Boolean,
    timeLabel: String,
    color: Color,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (edited) {
            Text(
                text = "edited",
                style = MaterialTheme.typography.labelSmall,
                color = color,
            )
        }
        Text(
            text = timeLabel,
            style = MaterialTheme.typography.labelSmall,
            color = color,
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ReactionChip(
    reaction: MobileReaction,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
) {
    val shape = RoundedCornerShape(LobbyRadius.Pill)
    val bg = if (reaction.reacted) {
        LobbyColors.Accent.copy(alpha = 0.18f)
    } else {
        LobbyColors.Elevated.copy(alpha = 0.72f)
    }
    val border = if (reaction.reacted) {
        LobbyColors.Accent.copy(alpha = 0.65f)
    } else {
        LobbyColors.Border
    }

    Surface(
        color = bg,
        shape = shape,
        border = BorderStroke(1.dp, border),
        modifier = Modifier
            .height(28.dp)
            .clip(shape)
            .combinedClickable(
                onClick = onClick,
                onLongClick = onLongClick,
            ),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            val sevenTvId = reaction.sevenTvId
            if (sevenTvId != null) {
                EmoteImage(
                    sevenTvId = sevenTvId,
                    name = reaction.emoteName ?: "emote",
                    width = (reaction.emoteWidth ?: 64u).toInt(),
                    height = (reaction.emoteHeight ?: 64u).toInt(),
                    targetHeight = 18.dp,
                )
            } else {
                Text(text = reaction.emoji, fontSize = 14.sp)
            }
            Text(
                text = reaction.count.toString(),
                style = MaterialTheme.typography.labelSmall,
                fontWeight = if (reaction.reacted) FontWeight.SemiBold else FontWeight.Medium,
                color = if (reaction.reacted) LobbyColors.Foreground else LobbyColors.ChromeSecondary,
            )
        }
    }
}

@Composable
private fun AttachmentCard(
    origin: String,
    attachment: MobileAttachment,
    isMe: Boolean,
    onOpenImage: () -> Unit,
    onOpenFile: () -> Unit,
) {
    val imageLoader = LocalLobbyImageLoader.current
    val pw = attachment.previewWidth
    val ph = attachment.previewHeight
    val isPreviewImage = attachment.mimeType.startsWith("image/") && pw != null && ph != null && pw > 0u && ph > 0u

    if (isPreviewImage && imageLoader != null) {
        val aspect = (pw.toFloat() / ph.toFloat()).coerceIn(0.45f, 2.4f)
        val shape = RoundedCornerShape(LobbyRadius.nested(LobbyRadius.Chat, 7.dp))
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 280.dp)
                .aspectRatio(aspect, matchHeightConstraintsFirst = false)
                .clip(shape)
                .background(LobbyColors.EditorBg)
                .border(1.dp, LobbyColors.Border, shape)
                .clickable(onClick = onOpenImage),
            contentAlignment = Alignment.Center,
        ) {
            AsyncImage(
                model = LobbyMediaRequest(
                    origin = origin,
                    blobId = attachment.id,
                    preview = true,
                ),
                imageLoader = imageLoader,
                contentDescription = attachment.name,
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
            )
        }
    } else {
        val shape = RoundedCornerShape(LobbyRadius.nested(LobbyRadius.Chat, 7.dp))
        Surface(
            color = if (isMe) Color(0x26000000) else LobbyColors.EditorBg,
            shape = shape,
            border = BorderStroke(1.dp, LobbyColors.Border),
            modifier = Modifier
                .fillMaxWidth()
                .clip(shape)
                .clickable(onClick = onOpenFile),
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    imageVector = LobbyIcons.File,
                    contentDescription = null,
                    tint = if (isMe) LobbyColors.ChromeSecondary else LobbyColors.Accent,
                    modifier = Modifier.size(20.dp),
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = attachment.name,
                        style = MaterialTheme.typography.labelLarge,
                        color = LobbyColors.Foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = formatByteSize(attachment.size.toLong()),
                        style = MaterialTheme.typography.labelSmall,
                        color = if (isMe) LobbyColors.OwnMeta else LobbyColors.MutedForeground,
                    )
                }
                Icon(
                    imageVector = LobbyIcons.Share,
                    contentDescription = "Open or share",
                    tint = if (isMe) LobbyColors.OwnMeta else LobbyColors.MutedForeground,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}

@Composable
private fun ReplyQuotePill(
    author: String,
    preview: String,
    deleted: Boolean,
    isMe: Boolean,
    emoteMap: ImmutableMap<String, MobileEmote>,
    onClick: (() -> Unit)?,
) {
    val imageLoader = LocalLobbyImageLoader.current
    val textColor = if (isMe) LobbyColors.ChromeSecondary else LobbyColors.MutedForeground

    val cleanPreview = remember(preview, deleted) {
        if (deleted) {
            preview
        } else {
            preview
                .replace(Regex("\\*\\*([^*]+)\\*\\*"), "$1")
                .replace(Regex("~~([^~]+)~~"), "$1")
                .replace(Regex("(?<!\\*)\\*([^*]+)\\*(?!\\*)"), "$1")
                .replace(Regex("`([^`]+)`"), "$1")
        }
    }

    val (annotated, inlineContent) = remember(author, cleanPreview, deleted, emoteMap, imageLoader != null) {
        val inlineMap = mutableMapOf<String, InlineTextContent>()
        val text = buildAnnotatedString {
            if (deleted) {
                append(cleanPreview)
            } else {
                withStyle(
                    SpanStyle(
                        fontWeight = FontWeight.SemiBold,
                        color = LobbyColors.Foreground,
                    ),
                ) {
                    append(author)
                }
                append(": ")
                var idx = 0
                for (m in EMOTE_TOKEN_REGEX.findAll(cleanPreview)) {
                    val emote = emoteMap[m.groupValues[1].lowercase()]
                    if (emote == null || imageLoader == null) continue
                    if (m.range.first > idx) append(cleanPreview.substring(idx, m.range.first))
                    val id = "reply_emote_${emote.sevenTvId}"
                    if (!inlineMap.containsKey(id)) {
                        val w = emoteBoxWidth(emote, 18f)
                        inlineMap[id] = InlineTextContent(
                            Placeholder(
                                width = w.sp,
                                height = 18.sp,
                                placeholderVerticalAlign = PlaceholderVerticalAlign.Center,
                            ),
                        ) {
                            EmoteImage(emote = emote, height = 18.dp)
                        }
                    }
                    appendInlineContent(id, m.value)
                    idx = m.range.last + 1
                }
                if (idx < cleanPreview.length) append(cleanPreview.substring(idx))
            }
        }
        text to inlineMap
    }

    val shape = RoundedCornerShape(7.dp)
    Row(
        modifier = Modifier
            .height(IntrinsicSize.Min)
            .clip(shape)
            .background(if (isMe) Color(0x1AFFFFFF) else Color(0x0DFFFFFF))
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(horizontal = 9.dp, vertical = 5.dp),
        horizontalArrangement = Arrangement.spacedBy(7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .width(3.dp)
                .fillMaxHeight()
                .clip(CircleShape)
                .background(if (isMe) LobbyColors.ChromeSecondary else LobbyColors.Accent),
        )
        Text(
            text = annotated,
            inlineContent = inlineContent,
            style = MaterialTheme.typography.bodySmall.copy(
                fontStyle = if (deleted) FontStyle.Italic else FontStyle.Normal,
            ),
            color = textColor,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Suppress("DEPRECATION")
@Composable
private fun ComposerDock(
    origin: String,
    draft: String,
    mode: ComposerMode,
    draftAttachments: List<MobileDraftAttachment>,
    members: List<MobileMember>,
    emotes: List<MobileEmote>,
    emoteMap: ImmutableMap<String, MobileEmote>,
    emotes7tvEnabled: Boolean,
    placeholder: String,
    onDraftChange: (String) -> Unit,
    onCancelMode: () -> Unit,
    onAttachClick: () -> Unit,
    onEmoteClick: () -> Unit,
    onRetryAttachment: (String) -> Unit,
    onRemoveAttachment: (String) -> Unit,
    onSend: () -> Unit,
) {
    var composerFocused by remember { mutableStateOf(false) }
    val uploadingOrFailed = draftAttachments.any {
        it.status == MobileDraftStatus.QUEUED ||
            it.status == MobileDraftStatus.UPLOADING ||
            it.status == MobileDraftStatus.FAILED
    }
    val canSend = !uploadingOrFailed && (draft.isNotBlank() || (mode !is ComposerMode.Editing && draftAttachments.isNotEmpty()))

    // Inline @mention or :emote autocomplete based on trailing token
    val trailingToken = remember(draft) {
        val lastSpace = draft.lastIndexOfAny(charArrayOf(' ', '\n', '\t'))
        draft.substring(lastSpace + 1)
    }
    val showEveryoneSuggestion = remember(trailingToken) {
        trailingToken.startsWith("@") && run {
            val q = trailingToken.substring(1).lowercase()
            q.isEmpty() || "everyone".startsWith(q)
        }
    }
    val mentionSuggestions = remember(trailingToken, members) {
        if (!trailingToken.startsWith("@")) {
            emptyList()
        } else {
            val q = trailingToken.substring(1).lowercase()
            members
                .filter { q.isEmpty() || it.username.lowercase().startsWith(q) }
                .take(6)
        }
    }
    val emoteSuggestions = remember(trailingToken, emotes, emotes7tvEnabled) {
        if (!emotes7tvEnabled || !trailingToken.startsWith(":") || trailingToken.length < 2 || trailingToken.endsWith(":")) {
            emptyList()
        } else {
            val q = trailingToken.substring(1).lowercase()
            val prefix = emotes.filter { it.name.lowercase().startsWith(q) }
            val contains = emotes.filter { !it.name.lowercase().startsWith(q) && it.name.lowercase().contains(q) }
            (prefix + contains).take(8)
        }
    }

    fun replaceTrailingToken(replacement: String) {
        val lastSpace = draft.lastIndexOfAny(charArrayOf(' ', '\n', '\t'))
        val prefix = if (lastSpace >= 0) draft.substring(0, lastSpace + 1) else ""
        onDraftChange("$prefix$replacement ")
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(LobbyColors.Sheet)
            .padding(start = 6.dp, end = 6.dp, top = 6.dp, bottom = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        // Inline @mention suggestions (including @everyone)
        AnimatedVisibility(
            visible = showEveryoneSuggestion || mentionSuggestions.isNotEmpty(),
            enter = expandVertically() + fadeIn(),
            exit = shrinkVertically() + fadeOut(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (showEveryoneSuggestion) {
                    Surface(
                        color = LobbyColors.Elevated,
                        shape = RoundedCornerShape(LobbyRadius.Control),
                        border = BorderStroke(1.dp, LobbyColors.Border),
                        modifier = Modifier
                            .clip(RoundedCornerShape(LobbyRadius.Control))
                            .clickable { replaceTrailingToken("@everyone") },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Icon(
                                imageVector = LobbyIcons.Users,
                                contentDescription = null,
                                tint = LobbyColors.Accent,
                                modifier = Modifier.size(13.dp),
                            )
                            Text(
                                text = "@everyone",
                                style = MaterialTheme.typography.labelMedium,
                                color = LobbyColors.Accent,
                            )
                        }
                    }
                }
                mentionSuggestions.forEach { member ->
                    Surface(
                        color = LobbyColors.Elevated,
                        shape = RoundedCornerShape(LobbyRadius.Control),
                        border = BorderStroke(1.dp, LobbyColors.Border),
                        modifier = Modifier
                            .clip(RoundedCornerShape(LobbyRadius.Control))
                            .clickable { replaceTrailingToken("@${member.username}") },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            PresenceDot(presence = member.presence, size = 7.dp)
                            Text(
                                text = "@${member.username}",
                                style = MaterialTheme.typography.labelMedium,
                                color = LobbyColors.Foreground,
                            )
                        }
                    }
                }
            }
        }

        // Inline :emote suggestions (prefix-ranked, with GIF pill for animated emotes)
        AnimatedVisibility(
            visible = emoteSuggestions.isNotEmpty(),
            enter = expandVertically() + fadeIn(),
            exit = shrinkVertically() + fadeOut(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                emoteSuggestions.forEach { emote ->
                    Surface(
                        color = LobbyColors.Elevated,
                        shape = RoundedCornerShape(LobbyRadius.Control),
                        border = BorderStroke(1.dp, LobbyColors.Border),
                        modifier = Modifier
                            .clip(RoundedCornerShape(LobbyRadius.Control))
                            .clickable { replaceTrailingToken(":${emote.name}:") },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 9.dp, vertical = 5.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            EmoteImage(emote = emote, height = 20.dp)
                            Text(
                                text = emote.name,
                                style = MaterialTheme.typography.labelMedium,
                                color = LobbyColors.ChromeSecondary,
                            )
                            if (emote.animated) {
                                Surface(
                                    color = LobbyColors.Muted,
                                    shape = RoundedCornerShape(4.dp),
                                ) {
                                    Text(
                                        text = "GIF",
                                        style = MaterialTheme.typography.labelSmall.copy(fontSize = 9.sp),
                                        color = LobbyColors.MutedForeground,
                                        modifier = Modifier.padding(horizontal = 4.dp, vertical = 1.dp),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }

        // Horizontal draft attachments strip (desktop `draft_strip.rs` parity)
        AnimatedVisibility(
            visible = draftAttachments.isNotEmpty() && mode !is ComposerMode.Editing,
            enter = expandVertically() + fadeIn(),
            exit = shrinkVertically() + fadeOut(),
        ) {
            LazyRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                contentPadding = PaddingValues(horizontal = 2.dp),
            ) {
                items(draftAttachments, key = { it.id }) { att ->
                    DraftAttachmentChip(
                        origin = origin,
                        attachment = att,
                        onRetry = { onRetryAttachment(att.id) },
                        onRemove = { onRemoveAttachment(att.id) },
                    )
                }
            }
        }

        // Unified composer card with desktop's inner Reply/Edit `ComposerBanner` strip
        val composerBorder by animateColorAsState(
            targetValue = if (composerFocused) LobbyColors.MutedForeground else LobbyColors.ComposerBorder,
            animationSpec = tween(150),
            label = "composerBorder",
        )
        Surface(
            color = LobbyColors.Composer,
            shape = RoundedCornerShape(LobbyRadius.Chat),
            border = BorderStroke(1.dp, composerBorder),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                AnimatedVisibility(
                    visible = mode !is ComposerMode.Normal,
                    enter = expandVertically() + fadeIn(),
                    exit = shrinkVertically() + fadeOut(),
                ) {
                    val bannerTopRadius = LobbyRadius.nested(LobbyRadius.Chat, 1.dp)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(
                                RoundedCornerShape(
                                    topStart = bannerTopRadius,
                                    topEnd = bannerTopRadius,
                                ),
                            )
                            .background(Color.White.copy(alpha = 0.05f))
                            .padding(start = 12.dp, end = 4.dp, top = 5.dp, bottom = 5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = if (mode is ComposerMode.Editing) LobbyIcons.Pencil else LobbyIcons.Reply,
                            contentDescription = null,
                            tint = LobbyColors.Accent,
                            modifier = Modifier.size(15.dp),
                        )
                        Row(
                            modifier = Modifier.weight(1f),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            when (mode) {
                                is ComposerMode.Replying -> {
                                    Text(
                                        text = mode.message.authorName,
                                        style = MaterialTheme.typography.labelMedium,
                                        fontWeight = FontWeight.SemiBold,
                                        color = LobbyColors.Foreground,
                                        maxLines = 1,
                                    )
                                    InlineEmoteSnippet(
                                        text = mode.message.content.ifBlank { "Attachment" },
                                        emoteMap = emoteMap,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = LobbyColors.MutedForeground,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                                is ComposerMode.Editing -> {
                                    Text(
                                        text = "Editing Message",
                                        style = MaterialTheme.typography.labelMedium,
                                        fontWeight = FontWeight.SemiBold,
                                        color = LobbyColors.Foreground,
                                        maxLines = 1,
                                    )
                                }
                                ComposerMode.Normal -> Unit
                            }
                        }
                        LobbyIconButton(
                            icon = LobbyIcons.Close,
                            contentDescription = "Cancel",
                            onClick = onCancelMode,
                            size = 32.dp,
                            iconSize = 15.dp,
                        )
                    }
                }

                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 52.dp)
                        .padding(horizontal = 6.dp, vertical = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (mode !is ComposerMode.Editing) {
                        LobbyIconButton(
                            icon = LobbyIcons.Paperclip,
                            contentDescription = "Attach photo or file",
                            onClick = onAttachClick,
                            contentColor = LobbyColors.ChromeSecondary,
                            size = 40.dp,
                            iconSize = 20.dp,
                        )
                    }
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .padding(horizontal = 6.dp, vertical = 6.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        if (draft.isEmpty()) {
                            Text(
                                text = placeholder,
                                style = MaterialTheme.typography.bodyLarge,
                                color = LobbyColors.MutedForeground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        BasicTextField(
                            value = draft,
                            onValueChange = onDraftChange,
                            maxLines = 5,
                            textStyle = MaterialTheme.typography.bodyLarge.copy(color = LobbyColors.Foreground),
                            cursorBrush = SolidColor(LobbyColors.Accent),
                            keyboardOptions = KeyboardOptions(
                                capitalization = KeyboardCapitalization.Sentences,
                                imeAction = ImeAction.Send,
                            ),
                            keyboardActions = KeyboardActions(onSend = { if (canSend) onSend() }),
                            modifier = Modifier
                                .fillMaxWidth()
                                .onFocusChanged { composerFocused = it.isFocused },
                        )
                    }
                    LobbyIconButton(
                        icon = LobbyIcons.Smile,
                        contentDescription = "Emoji & emotes",
                        onClick = onEmoteClick,
                        contentColor = LobbyColors.ChromeSecondary,
                        size = 40.dp,
                        iconSize = 20.dp,
                    )
                    LobbyIconButton(
                        icon = if (mode is ComposerMode.Editing) LobbyIcons.Check else LobbyIcons.Send,
                        contentDescription = if (mode is ComposerMode.Editing) "Save edit" else "Send",
                        onClick = onSend,
                        enabled = canSend,
                        containerColor = if (canSend) LobbyColors.Primary else LobbyColors.ElevatedHover,
                        contentColor = if (canSend) LobbyColors.Foreground else LobbyColors.MutedForeground,
                        size = 40.dp,
                        iconSize = 20.dp,
                        cornerRadius = LobbyRadius.Control,
                    )
                }
            }
        }
    }
}

@Composable
private fun DraftAttachmentChip(
    origin: String,
    attachment: MobileDraftAttachment,
    onRetry: () -> Unit,
    onRemove: () -> Unit,
) {
    val imageLoader = LocalLobbyImageLoader.current
    val failed = attachment.status == MobileDraftStatus.FAILED
    val shape = RoundedCornerShape(LobbyRadius.Control)
    Surface(
        color = if (failed) LobbyColors.DangerSurface else LobbyColors.Elevated,
        shape = shape,
        border = BorderStroke(
            1.dp,
            if (failed) LobbyColors.Danger.copy(alpha = 0.45f) else LobbyColors.Border,
        ),
        modifier = Modifier.widthIn(min = 140.dp, max = 230.dp),
    ) {
        Column {
            Row(
                modifier = Modifier.padding(start = 8.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                val blobId = attachment.previewBlobId
                if (blobId != null && imageLoader != null) {
                    AsyncImage(
                        model = LobbyMediaRequest(origin = origin, blobId = blobId, preview = true),
                        imageLoader = imageLoader,
                        contentDescription = attachment.name,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier
                            .size(32.dp)
                            .clip(RoundedCornerShape(6.dp))
                            .background(LobbyColors.EditorBg),
                    )
                } else {
                    Icon(
                        imageVector = LobbyIcons.File,
                        contentDescription = null,
                        tint = if (failed) LobbyColors.DangerText else LobbyColors.Accent,
                        modifier = Modifier.size(18.dp),
                    )
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = attachment.name,
                        style = MaterialTheme.typography.labelMedium,
                        color = LobbyColors.Foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = when (attachment.status) {
                            MobileDraftStatus.QUEUED -> "Waiting…"
                            MobileDraftStatus.UPLOADING -> "${(attachment.progress * 100).roundToInt()}%"
                            MobileDraftStatus.READY -> formatByteSize(attachment.size.toLong())
                            MobileDraftStatus.FAILED -> attachment.error ?: "Upload failed"
                        },
                        style = MaterialTheme.typography.labelSmall,
                        color = if (failed) LobbyColors.DangerText else LobbyColors.MutedForeground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (failed && attachment.retryable) {
                    LobbyIconButton(
                        icon = LobbyIcons.Refresh,
                        contentDescription = "Retry upload",
                        onClick = onRetry,
                        size = 30.dp,
                        iconSize = 15.dp,
                        contentColor = LobbyColors.Foreground,
                    )
                }
                LobbyIconButton(
                    icon = LobbyIcons.Close,
                    contentDescription = "Remove attachment",
                    onClick = onRemove,
                    size = 30.dp,
                    iconSize = 15.dp,
                    contentColor = LobbyColors.ChromeSecondary,
                )
            }
            if (attachment.status == MobileDraftStatus.UPLOADING || attachment.status == MobileDraftStatus.QUEUED) {
                LinearProgressIndicator(
                    progress = { attachment.progress.coerceIn(0.05f, 1f) },
                    modifier = Modifier.fillMaxWidth().height(2.dp),
                    color = LobbyColors.Accent,
                    trackColor = LobbyColors.Muted,
                )
            }
        }
    }
}

@Composable
private fun NoticeBanner(
    text: String,
    actionLabel: String?,
    danger: Boolean,
    onAction: () -> Unit,
) {
    Surface(
        color = if (danger) LobbyColors.DangerSurface else LobbyColors.Muted,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = text,
                style = MaterialTheme.typography.bodySmall,
                color = if (danger) LobbyColors.DangerText else LobbyColors.Warning,
                modifier = Modifier.weight(1f),
            )
            if (actionLabel != null) {
                Spacer(Modifier.width(10.dp))
                val shape = RoundedCornerShape(LobbyRadius.Control)
                Surface(
                    color = if (danger) LobbyColors.Primary else LobbyColors.Elevated,
                    shape = shape,
                    modifier = Modifier
                        .heightIn(min = 38.dp)
                        .clip(shape)
                        .clickable(onClick = onAction),
                ) {
                    Box(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = actionLabel,
                            style = MaterialTheme.typography.labelMedium,
                            color = LobbyColors.Foreground,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun AccessRequestRow(
    req: MobileAccessRequest,
    onVouch: (String) -> Unit,
    onDecline: (String) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(req.username, style = MaterialTheme.typography.titleSmall, color = LobbyColors.Foreground)
            Text(req.requesterLabel, style = MaterialTheme.typography.bodySmall, color = LobbyColors.ChromeSecondary)
        }
        val shape = RoundedCornerShape(LobbyRadius.Control)
        Surface(
            color = LobbyColors.DangerSurface,
            shape = shape,
            modifier = Modifier
                .heightIn(min = 42.dp)
                .clip(shape)
                .clickable { onDecline(req.id) },
        ) {
            Box(
                modifier = Modifier.padding(horizontal = 13.dp, vertical = 9.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "Decline",
                    style = MaterialTheme.typography.labelMedium,
                    color = LobbyColors.DangerText,
                )
            }
        }
        Surface(
            color = LobbyColors.Primary,
            shape = shape,
            modifier = Modifier
                .heightIn(min = 42.dp)
                .clip(shape)
                .clickable { onVouch(req.id) },
        ) {
            Box(
                modifier = Modifier.padding(horizontal = 15.dp, vertical = 9.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "Vouch",
                    style = MaterialTheme.typography.labelMedium,
                    color = LobbyColors.Foreground,
                )
            }
        }
    }
}

private fun phaseColor(phase: MobilePhase) = when (phase) {
    MobilePhase.CONNECTED -> LobbyColors.Success
    MobilePhase.CONNECTING, MobilePhase.RECONNECTING -> LobbyColors.Warning
    MobilePhase.OFFLINE, MobilePhase.UNAVAILABLE, MobilePhase.NEEDS_AUTH,
    MobilePhase.PROTOCOL_MISMATCH, MobilePhase.SESSION_REPLACED,
    -> LobbyColors.Danger
}
