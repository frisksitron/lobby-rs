package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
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
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import io.github.frisksitron.lobby.mobile.PlatformBackHandler
import io.github.frisksitron.lobby.mobile.ZoomableAttachmentImage
import io.github.frisksitron.lobby.mobile.model.LobbyEmoteRequest
import io.github.frisksitron.lobby.mobile.model.LobbyMediaRequest
import io.github.frisksitron.lobby.mobile.model.LocalLobbyImageLoader
import io.github.frisksitron.lobby.mobile.model.rememberBannerBitmap
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.ImmutableMap
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import kotlinx.collections.immutable.toImmutableMap
import uniffi.lobby_ffi.MobileAccessRequest
import uniffi.lobby_ffi.MobileAttachment
import uniffi.lobby_ffi.MobileEmote
import uniffi.lobby_ffi.MobileMember
import uniffi.lobby_ffi.MobileMessage
import uniffi.lobby_ffi.MobilePhase
import uniffi.lobby_ffi.MobilePresence
import uniffi.lobby_ffi.MobileSessionSnapshot
import uniffi.lobby_ffi.MobileVoicePhase
import kotlin.math.roundToInt

private const val GROUP_WITHIN_MS = 5L * 60L * 1000L
private const val GROUP_SPAN_MS = 10L * 60L * 1000L

private sealed interface FeedItem {
    val key: String

    data class DayDivider(override val key: String, val label: String) : FeedItem
    data class MessageItem(
        override val key: String,
        val msg: MobileMessage,
        val isMe: Boolean,
        val firstInGroup: Boolean,
        val lastInGroup: Boolean,
    ) : FeedItem
}

private fun buildFeedItems(messages: List<MobileMessage>, meId: String?): ImmutableList<FeedItem> {
    if (messages.isEmpty()) return persistentListOf()
    val out = ArrayList<FeedItem>(messages.size + 4)
    var lastDay: String? = null
    var groupAuthor: String? = null
    var groupStartMs = 0L
    var prevMs = 0L

    for (i in messages.indices) {
        val m = messages[i]
        val day = m.dayLabel
        val dayChanged = day != null && day != lastDay
        if (dayChanged) {
            out.add(FeedItem.DayDivider("day_${day}_$i", day))
            lastDay = day
        }

        val sameGroup = !dayChanged &&
            groupAuthor == m.authorId &&
            (m.createdAtMs - prevMs) in 0..GROUP_WITHIN_MS &&
            (m.createdAtMs - groupStartMs) in 0..GROUP_SPAN_MS

        val firstInGroup = !sameGroup
        if (firstInGroup) {
            groupAuthor = m.authorId
            groupStartMs = m.createdAtMs
        }
        prevMs = m.createdAtMs

        val next = messages.getOrNull(i + 1)
        val nextContinues = next != null &&
            (next.dayLabel == null || next.dayLabel == lastDay) &&
            next.authorId == m.authorId &&
            (next.createdAtMs - m.createdAtMs) in 0..GROUP_WITHIN_MS &&
            (next.createdAtMs - groupStartMs) in 0..GROUP_SPAN_MS

        out.add(
            FeedItem.MessageItem(
                key = m.id,
                msg = m,
                isMe = m.authorId == meId,
                firstInGroup = firstInGroup,
                lastInGroup = !nextContinues,
            ),
        )
    }
    return out.toImmutableList()
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatScreen(
    snapshot: MobileSessionSnapshot,
    draft: String,
    onDraftChange: (String) -> Unit,
    voiceNotice: String?,
    speakerphoneOn: Boolean,
    audioRouteLabel: String,
    onBackToLobbies: () -> Unit,
    onSendMessage: (String) -> Unit,
    onLoadOlder: () -> Unit,
    onRetry: () -> Unit,
    onJoinVoice: () -> Unit,
    onLeaveVoice: () -> Unit,
    onToggleMute: () -> Unit,
    onToggleDeafen: () -> Unit,
    onToggleSpeakerphone: () -> Unit,
    onDismissVoiceNotice: () -> Unit,
    onVouch: (String) -> Unit,
    onDecline: (String) -> Unit,
    onSignOut: () -> Unit,
    onSignInAgain: () -> Unit,
) {
    var showMembersSheet by remember { mutableStateOf(false) }
    var lightboxAttachment by remember { mutableStateOf<MobileAttachment?>(null) }
    val listState = rememberLazyListState()

    PlatformBackHandler {
        when {
            lightboxAttachment != null -> lightboxAttachment = null
            showMembersSheet -> showMembersSheet = false
            else -> onBackToLobbies()
        }
    }

    val feedItems = remember(snapshot.messages, snapshot.meId) {
        buildFeedItems(snapshot.messages, snapshot.meId)
    }
    val emoteMap = remember(snapshot.emotes) {
        snapshot.emotes.associateBy { it.name }.toImmutableMap()
    }

    val hasOlderRow = snapshot.hasOlder || snapshot.loadingOlder
    val hasMessages = feedItems.isNotEmpty() || snapshot.pendingMessages.isNotEmpty()
    val bottomAnchorIndex = (if (hasOlderRow) 1 else 0) +
        (if (!hasMessages) 1 else 0) +
        feedItems.size +
        snapshot.pendingMessages.size

    val lastMessageKey = snapshot.messages.lastOrNull()?.id ?: snapshot.pendingMessages.lastOrNull()?.nonce
    LaunchedEffect(bottomAnchorIndex, lastMessageKey) {
        if (hasMessages) {
            listState.scrollToItem(bottomAnchorIndex)
        }
    }

    val lobbyTitle = snapshot.lobbyName
        ?.takeIf { it.isNotBlank() }
        ?: snapshot.origin.removePrefix("https://").removePrefix("http://")
    val lobbyBanner = rememberBannerBitmap(snapshot.origin, snapshot.lobbyIconBlobId)
    val onlineCount = remember(snapshot.members) {
        snapshot.members.count { it.presence != MobilePresence.OFFLINE }
    }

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
            // Header bar with comfortable 48dp touch surfaces and desktop-style Lobby banner pill
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                LobbyIconButton(
                    icon = LobbyIcons.ChevronLeft,
                    contentDescription = "Lobbies",
                    onClick = onBackToLobbies,
                    size = 48.dp,
                    iconSize = 24.dp,
                )

                val headerShape = RoundedCornerShape(LobbyRadius.Control)
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .height(50.dp)
                        .clip(headerShape)
                        .background(LobbyColors.Sheet),
                ) {
                    if (lobbyBanner != null) {
                        RightFadeBannerBackdrop(
                            bitmap = lobbyBanner,
                            surface = LobbyColors.Sheet,
                            cornerRadius = LobbyRadius.Control,
                            modifier = Modifier.fillMaxSize(),
                        )
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(horizontal = if (lobbyBanner != null) 12.dp else 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(1.dp),
                        ) {
                            Text(
                                text = lobbyTitle,
                                style = MaterialTheme.typography.titleMedium,
                                color = LobbyColors.Foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(8.dp)
                                        .clip(CircleShape)
                                        .background(phaseColor(snapshot.phase)),
                                )
                                Text(
                                    text = when {
                                        snapshot.phase == MobilePhase.CONNECTED -> {
                                            "$onlineCount online · ${snapshot.members.size} members"
                                        }
                                        snapshot.phase == MobilePhase.CONNECTING && snapshot.members.isNotEmpty() -> {
                                            "Syncing… · ${snapshot.members.size} members"
                                        }
                                        else -> snapshot.phaseDetail
                                    },
                                    style = MaterialTheme.typography.labelSmall,
                                    color = if (lobbyBanner != null) LobbyColors.ChromeSecondary else LobbyColors.MutedForeground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                    if (lobbyBanner != null) {
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .border(1.dp, Color.White.copy(alpha = 0.12f), headerShape),
                        )
                    }
                }

                // Members pill button (48dp tall touch target)
                Surface(
                    color = LobbyColors.Elevated,
                    shape = RoundedCornerShape(LobbyRadius.Control),
                    border = BorderStroke(1.dp, LobbyColors.Border),
                    modifier = Modifier
                        .height(48.dp)
                        .clip(RoundedCornerShape(LobbyRadius.Control))
                        .clickable { showMembersSheet = true },
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = LobbyIcons.Users,
                            contentDescription = "Members",
                            tint = LobbyColors.ChromeSecondary,
                            modifier = Modifier.size(19.dp),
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
            VoiceSection(
                snapshot = snapshot,
                speakerphoneOn = speakerphoneOn,
                audioRouteLabel = audioRouteLabel,
                onJoinVoice = onJoinVoice,
                onLeaveVoice = onLeaveVoice,
                onToggleMute = onToggleMute,
                onToggleDeafen = onToggleDeafen,
                onToggleSpeakerphone = onToggleSpeakerphone,
            )

            // Rounded `#0B0E17` Page Surface holding chat + banners
            Surface(
                color = LobbyColors.Background,
                shape = RoundedCornerShape(topStart = LobbyRadius.Page, topEnd = LobbyRadius.Page),
                border = BorderStroke(1.dp, LobbyColors.Border),
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .padding(horizontal = 6.dp),
            ) {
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
                            actionLabel = "Sign In",
                            danger = true,
                            onAction = onSignInAgain,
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

                    snapshot.lastIssue?.let { issue ->
                        NoticeBanner(text = issue, actionLabel = null, danger = true, onAction = {})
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
                                AccessRequestRow(req = req, onVouch = onVouch, onDecline = onDecline)
                            }
                        }
                        HorizontalDivider(color = LobbyColors.Border)
                    }

                    // Message Feed
                    LazyColumn(
                        state = listState,
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth(),
                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 14.dp),
                    ) {
                        if (hasOlderRow) {
                            item(key = "__older__") {
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(bottom = 14.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Surface(
                                        color = LobbyColors.Elevated,
                                        shape = RoundedCornerShape(LobbyRadius.Control),
                                        border = BorderStroke(1.dp, LobbyColors.Border),
                                        modifier = Modifier
                                            .heightIn(min = 44.dp)
                                            .clip(RoundedCornerShape(LobbyRadius.Control))
                                            .clickable(enabled = !snapshot.loadingOlder, onClick = onLoadOlder),
                                    ) {
                                        Box(
                                            modifier = Modifier.padding(horizontal = 18.dp, vertical = 10.dp),
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            Text(
                                                text = if (snapshot.loadingOlder) "Loading older…" else "Load older messages",
                                                style = MaterialTheme.typography.labelMedium,
                                                color = LobbyColors.ChromeSecondary,
                                            )
                                        }
                                    }
                                }
                            }
                        }

                        if (!hasMessages) {
                            item(key = "__empty__") {
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(vertical = 72.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(
                                        text = if (snapshot.phase == MobilePhase.CONNECTED) {
                                            "Quiet in here. Say hello!"
                                        } else {
                                            snapshot.phaseDetail
                                        },
                                        style = MaterialTheme.typography.bodyLarge,
                                        color = LobbyColors.MutedForeground,
                                    )
                                }
                            }
                        }

                        items(feedItems, key = { it.key }) { item ->
                            when (item) {
                                is FeedItem.DayDivider -> DayDividerRow(label = item.label)
                                is FeedItem.MessageItem -> MessageBubbleRow(
                                    origin = snapshot.origin,
                                    item = item,
                                    emoteMap = emoteMap,
                                    onOpenImage = { lightboxAttachment = it },
                                )
                            }
                        }

                        items(snapshot.pendingMessages, key = { "pending_${it.nonce}" }) { pending ->
                            Spacer(Modifier.height(5.dp))
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.End,
                            ) {
                                Surface(
                                    color = LobbyColors.OwnMessage.copy(alpha = 0.55f),
                                    shape = RoundedCornerShape(LobbyRadius.Chat),
                                    border = BorderStroke(1.dp, LobbyColors.OwnBubbleBorder),
                                    modifier = Modifier.widthIn(max = 330.dp),
                                ) {
                                    Column(
                                        modifier = Modifier.padding(horizontal = 15.dp, vertical = 10.dp),
                                        verticalArrangement = Arrangement.spacedBy(3.dp),
                                    ) {
                                        FormattedMessageBody(
                                            content = pending.content,
                                            isMe = true,
                                            emoteMap = emoteMap,
                                            textAlpha = 0.78f,
                                        )
                                        Text(
                                            text = if (pending.queued) "queued" else "sending…",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = LobbyColors.OwnMeta,
                                            modifier = Modifier.align(Alignment.End),
                                        )
                                    }
                                }
                            }
                        }

                        item(key = "__bottom__") {
                            Spacer(Modifier.height(4.dp))
                        }
                    }
                }
            }

            // Lobby Composer Dock (`Surface::Composer` inside `#1A1C2C` bottom chrome)
            ComposerDock(
                draft = draft,
                placeholder = if (
                    snapshot.phase == MobilePhase.OFFLINE ||
                    snapshot.phase == MobilePhase.RECONNECTING
                ) {
                    "Offline — messages will queue"
                } else {
                    "Message $lobbyTitle"
                },
                onDraftChange = onDraftChange,
                onSend = {
                    if (draft.isNotBlank()) {
                        onSendMessage(draft)
                    }
                },
            )
        }

        // Full-screen Telephoto pinch-to-zoom image attachment lightbox
        lightboxAttachment?.let { att ->
            ImageLightboxOverlay(
                origin = snapshot.origin,
                attachment = att,
                onDismiss = { lightboxAttachment = null },
            )
        }
    }

    if (showMembersSheet) {
        ModalBottomSheet(
            onDismissRequest = { showMembersSheet = false },
            containerColor = LobbyColors.Sheet,
            dragHandle = {
                Box(
                    modifier = Modifier
                        .padding(top = 12.dp, bottom = 8.dp)
                        .size(width = 40.dp, height = 4.dp)
                        .clip(CircleShape)
                        .background(LobbyColors.InputBorder),
                )
            },
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .navigationBarsPadding()
                    .padding(horizontal = 16.dp, vertical = 6.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "Members · ${snapshot.members.size}",
                        style = MaterialTheme.typography.titleMedium,
                        color = LobbyColors.Foreground,
                    )
                    Surface(
                        color = LobbyColors.DangerSurface,
                        shape = RoundedCornerShape(LobbyRadius.Control),
                        modifier = Modifier
                            .heightIn(min = 44.dp)
                            .clip(RoundedCornerShape(LobbyRadius.Control))
                            .clickable {
                                showMembersSheet = false
                                onSignOut()
                            },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                imageVector = LobbyIcons.LogOut,
                                contentDescription = "Sign Out",
                                tint = LobbyColors.DangerText,
                                modifier = Modifier.size(17.dp),
                            )
                            Text(
                                text = "Sign Out",
                                style = MaterialTheme.typography.labelMedium,
                                color = LobbyColors.DangerText,
                            )
                        }
                    }
                }
                HorizontalDivider(color = LobbyColors.Border)
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 460.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                    contentPadding = PaddingValues(bottom = 20.dp),
                ) {
                    items(snapshot.members, key = { it.id }) { member ->
                        MemberBannerRow(
                            origin = snapshot.origin,
                            member = member,
                            isMe = member.id == snapshot.meId,
                            inVoiceGroup = false,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ImageLightboxOverlay(
    origin: String,
    attachment: MobileAttachment,
    onDismiss: () -> Unit,
) {
    val imageLoader = LocalLobbyImageLoader.current
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color(0xF505070E))
            .statusBarsPadding()
            .navigationBarsPadding(),
    ) {
        if (imageLoader != null) {
            ZoomableAttachmentImage(
                request = LobbyMediaRequest(
                    origin = origin,
                    blobId = attachment.id,
                    preview = false,
                    fullSize = attachment.size.toLong(),
                ),
                imageLoader = imageLoader,
                contentDescription = attachment.name,
                modifier = Modifier.fillMaxSize(),
            )
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .align(Alignment.TopCenter)
                .background(Color(0xAA0B0E17))
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
                Text(
                    text = attachment.name,
                    style = MaterialTheme.typography.titleSmall,
                    color = LobbyColors.Foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = formatByteSize(attachment.size.toLong()),
                    style = MaterialTheme.typography.labelSmall,
                    color = LobbyColors.MutedForeground,
                )
            }
            LobbyIconButton(
                icon = LobbyIcons.Close,
                contentDescription = "Close preview",
                onClick = onDismiss,
                containerColor = LobbyColors.Elevated,
                contentColor = LobbyColors.Foreground,
                size = 46.dp,
                iconSize = 22.dp,
            )
        }
    }
}

@Composable
private fun VoiceSection(
    snapshot: MobileSessionSnapshot,
    speakerphoneOn: Boolean,
    audioRouteLabel: String,
    onJoinVoice: () -> Unit,
    onLeaveVoice: () -> Unit,
    onToggleMute: () -> Unit,
    onToggleDeafen: () -> Unit,
    onToggleSpeakerphone: () -> Unit,
) {
    val voice = snapshot.voice
    val inVoiceMembers = remember(snapshot.members) { snapshot.members.filter { it.inVoice } }
    // Keep the last non-empty member list around while the exit animation runs so the
    // control tray never jumps upward into the member list's slot on Leave.
    var displayedVoiceMembers by remember { mutableStateOf(inVoiceMembers) }
    if (inVoiceMembers.isNotEmpty()) {
        displayedVoiceMembers = inVoiceMembers
    }
    val active = voice.phase != MobileVoicePhase.IDLE
    val expandSpring = remember {
        spring<IntSize>(
            dampingRatio = Spring.DampingRatioNoBouncy,
            stiffness = Spring.StiffnessMediumLow,
        )
    }

    val cardBg by animateColorAsState(
        targetValue = if (active || inVoiceMembers.isNotEmpty()) LobbyColors.VoiceCard else LobbyColors.Muted,
        animationSpec = tween(220),
        label = "voiceCardBg",
    )
    val cardBorder by animateColorAsState(
        targetValue = if (active) LobbyColors.VoiceCardBorder else LobbyColors.Border,
        animationSpec = tween(220),
        label = "voiceCardBorder",
    )
    val titleColor by animateColorAsState(
        targetValue = when {
            voice.phase == MobileVoicePhase.RECONNECTING -> LobbyColors.Warning
            active || inVoiceMembers.isNotEmpty() -> LobbyColors.Foreground
            else -> LobbyColors.MutedForeground
        },
        animationSpec = tween(180),
        label = "voiceTitleColor",
    )
    val statusPill: String? = when (voice.phase) {
        MobileVoicePhase.IDLE -> inVoiceMembers.takeIf { it.isNotEmpty() }?.let { "${it.size} in call" }
        MobileVoicePhase.JOINING -> "Joining…"
        MobileVoicePhase.RECONNECTING -> "Reconnecting…"
        MobileVoicePhase.IN_VOICE -> buildString {
            voice.rttMs?.let { append("${it}ms") }
            voice.mediaPath?.let {
                if (isNotEmpty()) append(" · ")
                append(it)
            }
        }.ifEmpty { null }
    }

    Surface(
        color = cardBg,
        shape = RoundedCornerShape(LobbyRadius.Page),
        border = BorderStroke(1.dp, cardBorder),
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 6.dp, end = 6.dp, bottom = 6.dp),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(44.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.weight(1f),
                ) {
                    // Fixed 20dp indicator slot so the "Voice" title never shifts horizontally
                    // or vertically while joining, connecting, or leaving.
                    Box(
                        modifier = Modifier.size(20.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        AnimatedContent(
                            targetState = voice.phase,
                            contentAlignment = Alignment.Center,
                            transitionSpec = {
                                (fadeIn(tween(150)) togetherWith fadeOut(tween(100)))
                                    .using(SizeTransform(clip = false))
                            },
                            label = "voiceIndicator",
                        ) { phase ->
                            when (phase) {
                                MobileVoicePhase.IDLE -> Icon(
                                    imageVector = LobbyIcons.Volume2,
                                    contentDescription = null,
                                    tint = if (inVoiceMembers.isNotEmpty()) LobbyColors.Accent else LobbyColors.MutedForeground,
                                    modifier = Modifier.size(20.dp),
                                )

                                MobileVoicePhase.JOINING -> CircularProgressIndicator(
                                    modifier = Modifier.size(16.dp),
                                    strokeWidth = 2.dp,
                                    color = LobbyColors.Accent,
                                )

                                MobileVoicePhase.IN_VOICE -> Box(
                                    modifier = Modifier
                                        .size(10.dp)
                                        .clip(CircleShape)
                                        .background(LobbyColors.Success),
                                )

                                MobileVoicePhase.RECONNECTING -> Box(
                                    modifier = Modifier
                                        .size(10.dp)
                                        .clip(CircleShape)
                                        .background(LobbyColors.Warning),
                                )
                            }
                        }
                    }

                    Text(
                        text = "Voice",
                        style = MaterialTheme.typography.titleSmall,
                        color = titleColor,
                        maxLines = 1,
                    )

                    AnimatedContent(
                        targetState = statusPill,
                        contentAlignment = Alignment.CenterStart,
                        transitionSpec = {
                            (fadeIn(tween(180)) togetherWith fadeOut(tween(120)))
                                .using(SizeTransform(clip = false))
                        },
                        label = "voiceStatusPill",
                    ) { pill ->
                        if (pill != null) {
                            Surface(
                                color = LobbyColors.VoiceControlWell,
                                shape = RoundedCornerShape(7.dp),
                            ) {
                                Text(
                                    text = pill,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = if (voice.phase == MobileVoicePhase.RECONNECTING) {
                                        LobbyColors.Warning
                                    } else {
                                        LobbyColors.ChromeSecondary
                                    },
                                    maxLines = 1,
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                                )
                            }
                        }
                    }
                }

                AnimatedVisibility(
                    visible = !active,
                    enter = fadeIn(tween(180)),
                    exit = fadeOut(tween(120)),
                ) {
                    val canJoin = snapshot.phase == MobilePhase.CONNECTED
                    Surface(
                        color = if (canJoin) LobbyColors.Primary else LobbyColors.Elevated,
                        shape = RoundedCornerShape(LobbyRadius.Control),
                        border = BorderStroke(
                            1.dp,
                            if (canJoin) LobbyColors.VoiceJoinRing.copy(alpha = 0.25f) else LobbyColors.Border,
                        ),
                        modifier = Modifier
                            .height(44.dp)
                            .clip(RoundedCornerShape(LobbyRadius.Control))
                            .clickable(enabled = canJoin, onClick = onJoinVoice),
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 16.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                imageVector = LobbyIcons.Phone,
                                contentDescription = null,
                                tint = if (canJoin) LobbyColors.Foreground else LobbyColors.MutedForeground,
                                modifier = Modifier.size(18.dp),
                            )
                            Text(
                                text = "Join Voice",
                                style = MaterialTheme.typography.labelLarge,
                                color = if (canJoin) LobbyColors.Foreground else LobbyColors.MutedForeground,
                            )
                        }
                    }
                }
            }

            AnimatedVisibility(
                visible = inVoiceMembers.isNotEmpty(),
                enter = expandVertically(animationSpec = expandSpring, expandFrom = Alignment.Top) +
                    fadeIn(tween(180)),
                exit = shrinkVertically(animationSpec = expandSpring, shrinkTowards = Alignment.Top) +
                    fadeOut(tween(150)),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 10.dp)
                        .animateContentSize(animationSpec = expandSpring),
                    verticalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    displayedVoiceMembers.forEach { member ->
                        key(member.id) {
                            MemberBannerRow(
                                origin = snapshot.origin,
                                member = member,
                                isMe = member.id == snapshot.meId,
                                inVoiceGroup = true,
                                connecting = member.id == snapshot.meId && voice.phase == MobileVoicePhase.JOINING,
                            )
                        }
                    }
                }
            }

            AnimatedVisibility(
                visible = active,
                enter = expandVertically(animationSpec = expandSpring, expandFrom = Alignment.Top) +
                    fadeIn(tween(180)),
                exit = shrinkVertically(animationSpec = expandSpring, shrinkTowards = Alignment.Top) +
                    fadeOut(tween(150)),
            ) {
                Box(modifier = Modifier.padding(top = 10.dp)) {
                    Surface(
                        color = LobbyColors.VoiceControlWell,
                        shape = RoundedCornerShape(12.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(5.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            VoiceActionButton(
                                icon = if (voice.muted) LobbyIcons.MicOff else LobbyIcons.Mic,
                                label = if (voice.muted) "Unmute" else "Mute",
                                onClick = onToggleMute,
                                containerColor = if (voice.muted) LobbyColors.DangerSurface else Color.Transparent,
                                contentColor = if (voice.muted) LobbyColors.DangerText else LobbyColors.Foreground,
                                modifier = Modifier.weight(1f),
                            )
                            VoiceActionButton(
                                icon = if (voice.deafened) LobbyIcons.HeadphoneOff else LobbyIcons.Headphones,
                                label = if (voice.deafened) "Undeafen" else "Deafen",
                                onClick = onToggleDeafen,
                                containerColor = if (voice.deafened) LobbyColors.DangerSurface else Color.Transparent,
                                contentColor = if (voice.deafened) LobbyColors.DangerText else LobbyColors.Foreground,
                                modifier = Modifier.weight(1f),
                            )
                            VoiceActionButton(
                                icon = if (speakerphoneOn) LobbyIcons.Volume2 else LobbyIcons.VolumeLow,
                                label = audioRouteLabel,
                                onClick = onToggleSpeakerphone,
                                containerColor = if (speakerphoneOn) LobbyColors.VoiceControlActive else Color.Transparent,
                                contentColor = LobbyColors.Foreground,
                                modifier = Modifier.weight(1.15f),
                            )
                            VoiceActionButton(
                                icon = LobbyIcons.PhoneOff,
                                label = "Leave",
                                onClick = onLeaveVoice,
                                containerColor = LobbyColors.DangerSurface,
                                contentColor = LobbyColors.DangerText,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun VoiceActionButton(
    icon: ImageVector,
    label: String,
    onClick: () -> Unit,
    containerColor: Color,
    contentColor: Color,
    modifier: Modifier = Modifier,
) {
    val shape = RoundedCornerShape(9.dp)
    Box(
        modifier = modifier
            .height(48.dp)
            .clip(shape)
            .background(containerColor)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = label,
                tint = contentColor,
                modifier = Modifier.size(19.dp),
            )
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = contentColor,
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
            .padding(vertical = 16.dp),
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
private fun MessageBubbleRow(
    origin: String,
    item: FeedItem.MessageItem,
    emoteMap: ImmutableMap<String, MobileEmote>,
    onOpenImage: (MobileAttachment) -> Unit,
) {
    val msg = item.msg
    val topSpace = if (item.firstInGroup) 14.dp else 4.dp

    val authorBanner = if (!item.isMe && item.firstInGroup) {
        rememberBannerBitmap(origin, msg.authorAvatarBlobId)
    } else {
        null
    }

    // Lobby desktop's exact joined-corner bubble geometry (`BUBBLE_RADIUS`, `JOINED_RADIUS`).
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

    Spacer(Modifier.height(topSpace))
    Column(
        modifier = Modifier.fillMaxWidth(),
        horizontalAlignment = if (item.isMe) Alignment.End else Alignment.Start,
        verticalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        if (!item.isMe && item.firstInGroup && authorBanner != null) {
            val pillShape = RoundedCornerShape(LobbyRadius.Control)
            Box(
                modifier = Modifier
                    .height(34.dp)
                    .widthIn(min = 164.dp, max = 270.dp)
                    .clip(pillShape)
                    .background(LobbyColors.OtherMessage),
                contentAlignment = Alignment.CenterStart,
            ) {
                RightFadeBannerBackdrop(
                    bitmap = authorBanner,
                    surface = LobbyColors.Background,
                    cornerRadius = LobbyRadius.Control,
                    modifier = Modifier.matchParentSize(),
                )
                Text(
                    text = msg.authorName,
                    style = MaterialTheme.typography.labelLarge,
                    color = LobbyColors.Foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 12.dp),
                )
                Box(
                    modifier = Modifier
                        .matchParentSize()
                        .border(1.dp, Color.White.copy(alpha = 0.12f), pillShape),
                )
            }
        }

        Surface(
            color = bubbleBg,
            shape = shape,
            border = BorderStroke(1.dp, bubbleBorder),
            modifier = Modifier.widthIn(min = 76.dp, max = 336.dp),
        ) {
            Column(
                modifier = Modifier.padding(horizontal = 15.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                val replyAuthor = msg.replyAuthor
                val replyPreview = msg.replyPreview
                if (replyAuthor != null && replyPreview != null) {
                    ReplyQuotePill(
                        author = replyAuthor,
                        preview = replyPreview,
                        isMe = item.isMe,
                        emoteMap = emoteMap,
                    )
                }

                if (!item.isMe && item.firstInGroup && authorBanner == null) {
                    Text(
                        text = msg.authorName,
                        style = MaterialTheme.typography.titleSmall,
                        color = LobbyColors.Foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                if (msg.content.isNotEmpty()) {
                    FormattedMessageBody(
                        content = msg.content,
                        isMe = item.isMe,
                        emoteMap = emoteMap,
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

                Row(
                    modifier = Modifier.align(Alignment.End),
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (msg.edited) {
                        Text(
                            text = "edited",
                            style = MaterialTheme.typography.labelSmall.copy(fontStyle = FontStyle.Italic),
                            color = metaColor,
                        )
                    }
                    Text(
                        text = msg.timeLabel,
                        style = MaterialTheme.typography.labelSmall,
                        color = metaColor,
                    )
                }
            }
        }
    }
}

@Composable
private fun AttachmentCard(
    origin: String,
    attachment: MobileAttachment,
    isMe: Boolean,
    onOpenImage: () -> Unit,
) {
    val imageLoader = LocalLobbyImageLoader.current
    val pw = attachment.previewWidth
    val ph = attachment.previewHeight
    val isPreviewImage = attachment.mimeType.startsWith("image/") && pw != null && ph != null && pw > 0u && ph > 0u

    if (isPreviewImage && imageLoader != null) {
        val aspect = (pw.toFloat() / ph.toFloat()).coerceIn(0.45f, 2.4f)
        val shape = RoundedCornerShape(LobbyRadius.Control)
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
        Surface(
            color = if (isMe) Color(0x26000000) else LobbyColors.EditorBg,
            shape = RoundedCornerShape(LobbyRadius.Control),
            border = BorderStroke(1.dp, LobbyColors.Border),
            modifier = Modifier.fillMaxWidth(),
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
            }
        }
    }
}

@Composable
private fun ReplyQuotePill(
    author: String,
    preview: String,
    isMe: Boolean,
    emoteMap: ImmutableMap<String, MobileEmote>,
) {
    val imageLoader = LocalLobbyImageLoader.current
    val textColor = if (isMe) LobbyColors.ChromeSecondary else LobbyColors.MutedForeground

    val (annotated, inlineContent) = remember(author, preview, emoteMap, imageLoader != null) {
        val inlineMap = mutableMapOf<String, InlineTextContent>()
        val text = buildAnnotatedString {
            append("$author: ")
            var idx = 0
            for (m in EMOTE_TOKEN_REGEX.findAll(preview)) {
                val emote = emoteMap[m.groupValues[1]]
                if (emote == null || imageLoader == null) continue
                if (m.range.first > idx) {
                    append(preview.substring(idx, m.range.first))
                }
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
            if (idx < preview.length) {
                append(preview.substring(idx))
            }
        }
        text to inlineMap
    }

    Row(
        modifier = Modifier
            .clip(RoundedCornerShape(7.dp))
            .background(if (isMe) Color(0x1AFFFFFF) else Color(0x0DFFFFFF))
            .padding(horizontal = 10.dp, vertical = 5.dp),
        horizontalArrangement = Arrangement.spacedBy(7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .width(3.dp)
                .height(18.dp)
                .clip(CircleShape)
                .background(if (isMe) LobbyColors.ChromeSecondary else LobbyColors.Accent),
        )
        Text(
            text = annotated,
            inlineContent = inlineContent,
            style = MaterialTheme.typography.bodySmall,
            color = textColor,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

private sealed interface BodyBlock {
    data class TextBlock(val text: String) : BodyBlock
    data class CodeBlock(val lang: String?, val code: String) : BodyBlock
}

private val FENCE_REGEX = Regex("```([a-zA-Z0-9_+-]*)\\r?\\n([\\s\\S]*?)```")
private val EMOTE_TOKEN_REGEX = Regex(":([A-Za-z0-9_+-]+):")
private val INLINE_TOKEN_REGEX = Regex("(https?://[^\\s<>()]+|`[^`\\n]+`|:([A-Za-z0-9_+-]+):)")

private fun emoteBoxWidth(emote: MobileEmote, targetH: Float): Float {
    val w = emote.width.toFloat().coerceAtLeast(1f)
    val h = emote.height.toFloat().coerceAtLeast(1f)
    return (targetH * (w / h)).coerceIn(targetH * 0.5f, targetH * 3.0f).roundToInt().toFloat()
}

private fun extractEmoteOnlyRun(
    content: String,
    emoteMap: Map<String, MobileEmote>,
): List<MobileEmote>? {
    if (emoteMap.isEmpty()) return null
    val trimmed = content.trim()
    if (trimmed.isEmpty()) return null
    val tokens = trimmed.split(Regex("\\s+"))
    if (tokens.isEmpty() || tokens.size > 12) return null
    val emotes = ArrayList<MobileEmote>(tokens.size)
    for (tok in tokens) {
        if (tok.length < 3 || !tok.startsWith(":") || !tok.endsWith(":")) return null
        val name = tok.substring(1, tok.length - 1)
        val emote = emoteMap[name] ?: return null
        emotes.add(emote)
    }
    return emotes
}

private fun splitBodyBlocks(content: String): List<BodyBlock> {
    val blocks = mutableListOf<BodyBlock>()
    var cursor = 0
    for (match in FENCE_REGEX.findAll(content)) {
        if (match.range.first > cursor) {
            val plain = content.substring(cursor, match.range.first).trim('\n', '\r')
            if (plain.isNotEmpty()) blocks.add(BodyBlock.TextBlock(plain))
        }
        val lang = match.groupValues[1].trim().ifEmpty { null }
        val code = match.groupValues[2].trimEnd('\n', '\r')
        blocks.add(BodyBlock.CodeBlock(lang, code))
        cursor = match.range.last + 1
    }
    if (cursor < content.length) {
        val tail = content.substring(cursor).trim('\n', '\r')
        if (tail.isNotEmpty()) blocks.add(BodyBlock.TextBlock(tail))
    }
    if (blocks.isEmpty()) blocks.add(BodyBlock.TextBlock(content))
    return blocks
}

@Composable
private fun EmoteImage(
    emote: MobileEmote,
    height: Dp,
    modifier: Modifier = Modifier,
) {
    val imageLoader = LocalLobbyImageLoader.current ?: return
    val widthDp = emoteBoxWidth(emote, height.value).dp
    AsyncImage(
        model = LobbyEmoteRequest(emote.sevenTvId),
        imageLoader = imageLoader,
        contentDescription = ":${emote.name}:",
        contentScale = ContentScale.Fit,
        modifier = modifier.size(width = widthDp, height = height),
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FormattedMessageBody(
    content: String,
    isMe: Boolean,
    emoteMap: ImmutableMap<String, MobileEmote>,
    textAlpha: Float = 1f,
) {
    val imageLoader = LocalLobbyImageLoader.current
    val emoteOnly = remember(content, emoteMap) { extractEmoteOnlyRun(content, emoteMap) }
    if (emoteOnly != null && imageLoader != null) {
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            emoteOnly.forEach { emote ->
                EmoteImage(emote = emote, height = 46.dp)
            }
        }
        return
    }

    val blocks = remember(content) { splitBodyBlocks(content) }
    val linkColor = if (isMe) Color(0xFFE3D8FF) else LobbyColors.Accent
    val inlineCodeBg = if (isMe) Color(0x2E000000) else LobbyColors.EditorBg

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        blocks.forEach { block ->
            when (block) {
                is BodyBlock.CodeBlock -> {
                    Surface(
                        color = LobbyColors.EditorBg,
                        shape = RoundedCornerShape(LobbyRadius.Control),
                        border = BorderStroke(1.dp, LobbyColors.Border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            if (block.lang != null) {
                                Text(
                                    text = block.lang,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = LobbyColors.MutedForeground,
                                )
                            }
                            Text(
                                text = block.code,
                                fontFamily = FontFamily.Monospace,
                                fontSize = 13.5.sp,
                                lineHeight = 19.sp,
                                color = LobbyColors.Foreground,
                                modifier = Modifier.horizontalScroll(rememberScrollState()),
                            )
                        }
                    }
                }

                is BodyBlock.TextBlock -> {
                    val (annotated, inlineContent) = remember(block.text, isMe, emoteMap, imageLoader != null) {
                        val inlineMap = mutableMapOf<String, InlineTextContent>()
                        val str = buildAnnotatedString {
                            var idx = 0
                            for (m in INLINE_TOKEN_REGEX.findAll(block.text)) {
                                val tok = m.value
                                val emoteName = m.groupValues.getOrNull(2).orEmpty()
                                if (emoteName.isNotEmpty()) {
                                    val emote = emoteMap[emoteName]
                                    if (emote == null || imageLoader == null) continue
                                    if (m.range.first > idx) {
                                        append(block.text.substring(idx, m.range.first))
                                    }
                                    val id = "emote_${emote.sevenTvId}"
                                    if (!inlineMap.containsKey(id)) {
                                        val w = emoteBoxWidth(emote, 26f)
                                        inlineMap[id] = InlineTextContent(
                                            Placeholder(
                                                width = w.sp,
                                                height = 26.sp,
                                                placeholderVerticalAlign = PlaceholderVerticalAlign.Center,
                                            ),
                                        ) {
                                            EmoteImage(emote = emote, height = 26.dp)
                                        }
                                    }
                                    appendInlineContent(id, tok)
                                    idx = m.range.last + 1
                                    continue
                                }

                                if (m.range.first > idx) {
                                    append(block.text.substring(idx, m.range.first))
                                }
                                if (tok.startsWith("`") && tok.endsWith("`") && tok.length >= 2) {
                                    withStyle(
                                        SpanStyle(
                                            fontFamily = FontFamily.Monospace,
                                            fontSize = 14.5.sp,
                                            background = inlineCodeBg,
                                            color = LobbyColors.Foreground,
                                        ),
                                    ) {
                                        append(" ${tok.substring(1, tok.length - 1)} ")
                                    }
                                } else {
                                    withLink(
                                        LinkAnnotation.Url(
                                            url = tok,
                                            styles = TextLinkStyles(
                                                style = SpanStyle(
                                                    color = linkColor,
                                                    textDecoration = TextDecoration.Underline,
                                                ),
                                            ),
                                        ),
                                    ) {
                                        append(tok)
                                    }
                                }
                                idx = m.range.last + 1
                            }
                            if (idx < block.text.length) {
                                append(block.text.substring(idx))
                            }
                        }
                        str to inlineMap
                    }
                    Text(
                        text = annotated,
                        inlineContent = inlineContent,
                        style = MaterialTheme.typography.bodyLarge,
                        color = LobbyColors.Foreground.copy(alpha = textAlpha),
                    )
                }
            }
        }
    }
}

private fun formatByteSize(bytes: Long): String {
    if (bytes < 1024L) return "$bytes B"
    val kb = bytes / 1024.0
    if (kb < 1024.0) return "${(kb * 10).roundToInt() / 10.0} KB"
    val mb = kb / 1024.0
    if (mb < 1024.0) return "${(mb * 10).roundToInt() / 10.0} MB"
    val gb = mb / 1024.0
    return "${(gb * 10).roundToInt() / 10.0} GB"
}

@Composable
private fun ComposerDock(
    draft: String,
    placeholder: String,
    onDraftChange: (String) -> Unit,
    onSend: () -> Unit,
) {
    val canSend = draft.isNotBlank()
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .background(LobbyColors.Sheet)
            .padding(horizontal = 10.dp, vertical = 10.dp),
    ) {
        Surface(
            color = LobbyColors.Composer,
            shape = RoundedCornerShape(LobbyRadius.Chat),
            border = BorderStroke(1.dp, LobbyColors.ComposerBorder),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 56.dp)
                    .padding(start = 16.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .padding(vertical = 6.dp),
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
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                        keyboardActions = KeyboardActions(onSend = { onSend() }),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                LobbyIconButton(
                    icon = LobbyIcons.ArrowUp,
                    contentDescription = "Send",
                    onClick = onSend,
                    enabled = canSend,
                    containerColor = if (canSend) LobbyColors.Primary else LobbyColors.ElevatedHover,
                    contentColor = if (canSend) LobbyColors.Foreground else LobbyColors.MutedForeground,
                    size = 44.dp,
                    iconSize = 22.dp,
                    cornerRadius = LobbyRadius.Control,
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
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = text,
                style = MaterialTheme.typography.bodyMedium,
                color = if (danger) LobbyColors.DangerText else LobbyColors.Warning,
                modifier = Modifier.weight(1f),
            )
            if (actionLabel != null) {
                Spacer(Modifier.width(10.dp))
                Surface(
                    color = if (danger) LobbyColors.Primary else LobbyColors.Elevated,
                    shape = RoundedCornerShape(LobbyRadius.Control),
                    modifier = Modifier
                        .heightIn(min = 42.dp)
                        .clip(RoundedCornerShape(LobbyRadius.Control))
                        .clickable(onClick = onAction),
                ) {
                    Box(
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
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

/**
 * Desktop-faithful `MemberRow` (`crates/lobby-desktop/src/components/member_row.rs`):
 * rounded card backed by the Member's `right_fade_banner`, with presence/speaking dot on the left,
 * crisp speaking or banner rim, and Voice status icons on the right.
 */
@Composable
private fun MemberBannerRow(
    origin: String,
    member: MobileMember,
    isMe: Boolean,
    inVoiceGroup: Boolean,
    connecting: Boolean = false,
) {
    val banner = rememberBannerBitmap(origin, member.avatarBlobId)
    val bannerInitiallyPresent = remember(origin, member.avatarBlobId) { banner != null }
    val bannerAlpha by animateFloatAsState(
        targetValue = if (banner != null) 1f else 0f,
        animationSpec = tween(if (bannerInitiallyPresent) 0 else 180),
        label = "memberBannerAlpha",
    )
    val offline = member.presence == MobilePresence.OFFLINE
    val speaking = member.inVoice && member.speaking && !member.muted && !connecting
    val radius = if (inVoiceGroup) LobbyRadius.Control else LobbyRadius.Page
    val shape = RoundedCornerShape(radius)
    val rowHeight = if (inVoiceGroup) 48.dp else 56.dp
    val surfaceColor = if (inVoiceGroup) LobbyColors.VoiceCard else LobbyColors.Sheet
    val baseFill = if (inVoiceGroup) LobbyColors.VoiceControlWell else LobbyColors.Muted

    val rimColor by animateColorAsState(
        targetValue = when {
            speaking -> LobbyColors.Success.copy(alpha = 0.90f)
            connecting -> LobbyColors.Accent.copy(alpha = 0.45f)
            banner != null -> Color.White.copy(alpha = 0.10f)
            else -> LobbyColors.Border
        },
        animationSpec = tween(160),
        label = "memberRimColor",
    )

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(rowHeight)
            .clip(shape)
            .background(if (banner != null) surfaceColor else baseFill),
    ) {
        if (banner != null) {
            RightFadeBannerBackdrop(
                bitmap = banner,
                surface = LobbyColors.Sheet,
                cornerRadius = radius,
                dimmed = offline && !inVoiceGroup,
                modifier = Modifier
                    .fillMaxSize()
                    .alpha(bannerAlpha),
            )
        }
        Row(
            modifier = Modifier
                .fillMaxSize()
                .padding(horizontal = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (inVoiceGroup) {
                val dotAlpha = if (connecting) {
                    val pulse = rememberInfiniteTransition(label = "voiceJoinDot")
                    pulse.animateFloat(
                        initialValue = 0.35f,
                        targetValue = 0.95f,
                        animationSpec = infiniteRepeatable(
                            animation = tween(650),
                            repeatMode = RepeatMode.Reverse,
                        ),
                        label = "voiceJoinDotAlpha",
                    ).value
                } else {
                    1f
                }
                val dotColor = when {
                    connecting -> LobbyColors.Accent.copy(alpha = dotAlpha)
                    speaking -> LobbyColors.Success
                    else -> Color.White.copy(alpha = 0.30f)
                }
                Box(
                    modifier = Modifier
                        .size(10.dp)
                        .clip(CircleShape)
                        .background(dotColor),
                )
            } else {
                PresenceDot(presence = member.presence, size = 10.dp)
            }

            Text(
                text = if (isMe && !inVoiceGroup) "${member.username} (you)" else member.username,
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = if (banner != null || speaking) FontWeight.SemiBold else FontWeight.Medium,
                color = if (offline && !inVoiceGroup) LobbyColors.MutedForeground else LobbyColors.Foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )

            if (member.inVoice) {
                if (inVoiceGroup) {
                    if (member.deafened) {
                        Icon(
                            imageVector = LobbyIcons.HeadphoneOff,
                            contentDescription = "Deafened",
                            tint = LobbyColors.DangerText,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    if (member.muted) {
                        Icon(
                            imageVector = LobbyIcons.MicOff,
                            contentDescription = "Muted",
                            tint = LobbyColors.DangerText,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                } else {
                    val tag = when {
                        member.deafened -> "Deafened"
                        member.muted -> "Muted"
                        member.speaking -> "Speaking"
                        else -> "In Voice"
                    }
                    Surface(
                        color = if (member.speaking) LobbyColors.Success else LobbyColors.VoiceCard,
                        shape = RoundedCornerShape(7.dp),
                    ) {
                        Text(
                            text = tag,
                            style = MaterialTheme.typography.labelSmall,
                            color = if (member.speaking) LobbyColors.OnSuccess else LobbyColors.Accent,
                            modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
                        )
                    }
                }
            }
        }
        Box(
            modifier = Modifier
                .fillMaxSize()
                .border(
                    width = if (speaking) 1.5.dp else 1.dp,
                    color = rimColor,
                    shape = shape,
                ),
        )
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
        MemberAvatar(name = req.username, size = 34.dp)
        Column(modifier = Modifier.weight(1f)) {
            Text(req.username, style = MaterialTheme.typography.titleSmall, color = LobbyColors.Foreground)
            Text(req.requesterLabel, style = MaterialTheme.typography.bodySmall, color = LobbyColors.ChromeSecondary)
        }
        Surface(
            color = LobbyColors.DangerSurface,
            shape = RoundedCornerShape(LobbyRadius.Control),
            modifier = Modifier
                .heightIn(min = 44.dp)
                .clip(RoundedCornerShape(LobbyRadius.Control))
                .clickable { onDecline(req.id) },
        ) {
            Box(
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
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
            shape = RoundedCornerShape(LobbyRadius.Control),
            modifier = Modifier
                .heightIn(min = 44.dp)
                .clip(RoundedCornerShape(LobbyRadius.Control))
                .clickable { onVouch(req.id) },
        ) {
            Box(
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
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
