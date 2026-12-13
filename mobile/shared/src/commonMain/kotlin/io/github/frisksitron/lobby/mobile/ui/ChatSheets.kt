package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.frisksitron.lobby.mobile.AudioRouteKind
import io.github.frisksitron.lobby.mobile.AudioRouteOption
import io.github.frisksitron.lobby.mobile.HapticKind
import io.github.frisksitron.lobby.mobile.ZoomableAttachmentImage
import io.github.frisksitron.lobby.mobile.model.LobbyMediaRequest
import io.github.frisksitron.lobby.mobile.model.LocalLobbyImageLoader
import io.github.frisksitron.lobby.mobile.rememberHaptics
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import kotlinx.coroutines.delay
import uniffi.lobby_ffi.MobileAttachment
import uniffi.lobby_ffi.MobileMessage
import uniffi.lobby_ffi.MobileReaction
import uniffi.lobby_ffi.MobileSessionSnapshot

internal val QUICK_REACTIONS = listOf("👍", "❤️", "😂", "🔥", "🎉", "👀")

@Composable
internal fun SheetDragHandle() {
    Box(
        modifier = Modifier
            .padding(top = 12.dp, bottom = 8.dp)
            .size(width = 40.dp, height = 4.dp)
            .clip(CircleShape)
            .background(LobbyColors.InputBorder),
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MessageActionsSheet(
    message: MobileMessage,
    isMe: Boolean,
    onDismiss: () -> Unit,
    onReact: (emoji: String, alreadyReacted: Boolean) -> Unit,
    onOpenEmoteReactionPicker: () -> Unit,
    onReply: () -> Unit,
    onCopy: () -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
) {
    val haptics = rememberHaptics()
    val reactedEmojis = remember(message.reactions) {
        message.reactions.filter { it.reacted }.map { it.emoji }.toSet()
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = LobbyColors.Sheet,
        dragHandle = { SheetDragHandle() },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            // Quick reactions row (matching desktop's 6 quick reactions + emote picker)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                QUICK_REACTIONS.forEach { emoji ->
                    val active = emoji in reactedEmojis
                    Surface(
                        color = if (active) LobbyColors.AccentSubtle else LobbyColors.Elevated,
                        shape = CircleShape,
                        border = BorderStroke(
                            1.dp,
                            if (active) LobbyColors.Accent.copy(alpha = 0.65f) else LobbyColors.Border,
                        ),
                        modifier = Modifier
                            .size(46.dp)
                            .clip(CircleShape)
                            .clickable(
                                interactionSource = remember { MutableInteractionSource() },
                                indication = ripple(color = LobbyColors.Accent),
                            ) {
                                haptics(HapticKind.TICK)
                                onReact(emoji, active)
                                onDismiss()
                            },
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Text(text = emoji, fontSize = 21.sp)
                        }
                    }
                }
                // Always show the unified emoji & 7TV picker button even when a Lobby has 0 7TV emotes.
                Surface(
                    color = LobbyColors.Elevated,
                    shape = CircleShape,
                    border = BorderStroke(1.dp, LobbyColors.Border),
                    modifier = Modifier
                        .size(46.dp)
                        .clip(CircleShape)
                        .clickable {
                            haptics(HapticKind.TICK)
                            onDismiss()
                            onOpenEmoteReactionPicker()
                        },
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = LobbyIcons.Smile,
                            contentDescription = "More emoji and emotes",
                            tint = LobbyColors.Accent,
                            modifier = Modifier.size(21.dp),
                        )
                    }
                }
            }

            HorizontalDivider(color = LobbyColors.Border)

            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                SheetActionRow(
                    icon = LobbyIcons.Reply,
                    label = "Reply",
                    onClick = {
                        haptics(HapticKind.TICK)
                        onDismiss()
                        onReply()
                    },
                )
                if (message.content.isNotBlank()) {
                    SheetActionRow(
                        icon = LobbyIcons.Copy,
                        label = "Copy Message",
                        onClick = {
                            haptics(HapticKind.CONFIRM)
                            onDismiss()
                            onCopy()
                        },
                    )
                }
                if (isMe) {
                    SheetActionRow(
                        icon = LobbyIcons.Pencil,
                        label = "Edit",
                        onClick = {
                            haptics(HapticKind.TICK)
                            onDismiss()
                            onEdit()
                        },
                    )
                    SheetActionRow(
                        icon = LobbyIcons.Trash,
                        label = "Delete",
                        danger = true,
                        onClick = {
                            haptics(HapticKind.TICK)
                            onDismiss()
                            onDelete()
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun SheetActionRow(
    icon: ImageVector,
    label: String,
    danger: Boolean = false,
    onClick: () -> Unit,
) {
    val shape = RoundedCornerShape(LobbyRadius.Control)
    val fg = if (danger) LobbyColors.DangerText else LobbyColors.Foreground
    val iconTint = if (danger) LobbyColors.Danger else LobbyColors.ChromeSecondary
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(50.dp)
            .clip(shape)
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = ripple(color = if (danger) LobbyColors.Danger else LobbyColors.Accent),
                onClick = onClick,
            )
            .padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = iconTint,
            modifier = Modifier.size(20.dp),
        )
        Text(
            text = label,
            style = MaterialTheme.typography.bodyLarge,
            color = fg,
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ReactionReactorsSheet(
    reaction: MobileReaction,
    onToggle: () -> Unit,
    onDismiss: () -> Unit,
) {
    val haptics = rememberHaptics()
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = LobbyColors.Sheet,
        dragHandle = { SheetDragHandle() },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    val sevenTvId = reaction.sevenTvId
                    if (sevenTvId != null) {
                        EmoteImage(
                            sevenTvId = sevenTvId,
                            name = reaction.emoteName ?: "emote",
                            width = reaction.emoteWidth?.toInt() ?: 64,
                            height = reaction.emoteHeight?.toInt() ?: 64,
                            targetHeight = 26.dp,
                        )
                    } else {
                        Text(text = reaction.emoji, fontSize = 22.sp)
                    }
                    Text(
                        text = reaction.emoteName?.let { ":$it:" } ?: reaction.emoji,
                        style = MaterialTheme.typography.titleMedium,
                        color = LobbyColors.Foreground,
                    )
                }
                TextButton(
                    onClick = {
                        haptics(HapticKind.TICK)
                        onToggle()
                        onDismiss()
                    },
                ) {
                    Text(
                        text = if (reaction.reacted) "Remove mine" else "Add mine",
                        color = LobbyColors.Accent,
                    )
                }
            }
            HorizontalDivider(color = LobbyColors.Border)
            reaction.reactors.forEach { name ->
                Text(
                    text = name,
                    style = MaterialTheme.typography.bodyLarge,
                    color = LobbyColors.Foreground,
                    modifier = Modifier.padding(vertical = 4.dp),
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AttachmentActionSheet(
    attachment: MobileAttachment,
    onSave: () -> Unit,
    onShare: () -> Unit,
    onDismiss: () -> Unit,
) {
    val haptics = rememberHaptics()
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = LobbyColors.Sheet,
        dragHandle = { SheetDragHandle() },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = attachment.name,
                style = MaterialTheme.typography.titleMedium,
                color = LobbyColors.Foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = formatByteSize(attachment.size.toLong()),
                style = MaterialTheme.typography.labelSmall,
                color = LobbyColors.MutedForeground,
                modifier = Modifier.padding(bottom = 4.dp),
            )
            SheetActionRow(
                icon = LobbyIcons.Download,
                label = "Save to device",
                onClick = {
                    haptics(HapticKind.CONFIRM)
                    onDismiss()
                    onSave()
                },
            )
            SheetActionRow(
                icon = LobbyIcons.Share,
                label = "Share file",
                onClick = {
                    haptics(HapticKind.TICK)
                    onDismiss()
                    onShare()
                },
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AttachmentSourceSheet(
    onPickPhoto: () -> Unit,
    onPickDocument: () -> Unit,
    onDismiss: () -> Unit,
) {
    val haptics = rememberHaptics()
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = LobbyColors.Sheet,
        dragHandle = { SheetDragHandle() },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = "Attach to message",
                style = MaterialTheme.typography.titleMedium,
                color = LobbyColors.Foreground,
                modifier = Modifier.padding(bottom = 4.dp),
            )
            SheetActionRow(
                icon = LobbyIcons.Image,
                label = "Photo or video",
                onClick = {
                    haptics(HapticKind.TICK)
                    onDismiss()
                    onPickPhoto()
                },
            )
            SheetActionRow(
                icon = LobbyIcons.File,
                label = "File from device",
                onClick = {
                    haptics(HapticKind.TICK)
                    onDismiss()
                    onPickDocument()
                },
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AudioRouteSheet(
    routes: List<AudioRouteOption>,
    onSelect: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val haptics = rememberHaptics()
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = LobbyColors.Sheet,
        dragHandle = { SheetDragHandle() },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = "Audio output",
                style = MaterialTheme.typography.titleMedium,
                color = LobbyColors.Foreground,
                modifier = Modifier.padding(bottom = 4.dp),
            )
            routes.forEach { route ->
                val icon = when (route.kind) {
                    AudioRouteKind.BLUETOOTH -> LobbyIcons.Bluetooth
                    AudioRouteKind.SPEAKER -> LobbyIcons.Volume2
                    AudioRouteKind.HEADSET -> LobbyIcons.Headphones
                    AudioRouteKind.EARPIECE, AudioRouteKind.OTHER -> LobbyIcons.VolumeLow
                }
                val shape = RoundedCornerShape(LobbyRadius.Control)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(52.dp)
                        .clip(shape)
                        .background(if (route.active) LobbyColors.AccentSubtle else Color.Transparent)
                        .clickable {
                            haptics(HapticKind.TOGGLE)
                            onSelect(route.id)
                            onDismiss()
                        }
                        .padding(horizontal = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = if (route.active) LobbyColors.Accent else LobbyColors.ChromeSecondary,
                        modifier = Modifier.size(20.dp),
                    )
                    Text(
                        text = route.label,
                        style = MaterialTheme.typography.bodyLarge,
                        color = LobbyColors.Foreground,
                        modifier = Modifier.weight(1f),
                    )
                    if (route.active) {
                        Icon(
                            imageVector = LobbyIcons.Check,
                            contentDescription = "Active",
                            tint = LobbyColors.Accent,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SearchMessagesSheet(
    snapshot: MobileSessionSnapshot,
    onSearch: (String) -> Unit,
    onSearchMore: () -> Unit,
    onJumpToMessage: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val haptics = rememberHaptics()
    var query by remember { mutableStateOf(snapshot.search.query) }

    LaunchedEffect(query) {
        if (query != snapshot.search.query) {
            if (query.isNotBlank()) delay(200L)
            onSearch(query)
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = LobbyColors.Sheet,
        dragHandle = { SheetDragHandle() },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = "Search ${snapshot.lobbyName ?: "Lobby"}",
                style = MaterialTheme.typography.titleMedium,
                color = LobbyColors.Foreground,
            )
            LobbyTextField(
                value = query,
                onValueChange = { query = it },
                placeholder = "Search Messages…",
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { onSearch(query) }),
                leading = {
                    Icon(
                        imageVector = LobbyIcons.Search,
                        contentDescription = null,
                        tint = LobbyColors.MutedForeground,
                        modifier = Modifier.padding(end = 8.dp).size(18.dp),
                    )
                },
                trailing = if (query.isNotEmpty()) {
                    {
                        LobbyIconButton(
                            icon = LobbyIcons.Close,
                            contentDescription = "Clear search",
                            onClick = {
                                query = ""
                                onSearch("")
                            },
                            size = 36.dp,
                            iconSize = 18.dp,
                        )
                    }
                } else {
                    null
                },
            )

            when {
                snapshot.search.loading && snapshot.search.results.isEmpty() -> {
                    Box(
                        modifier = Modifier.fillMaxWidth().height(120.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(22.dp),
                            strokeWidth = 2.dp,
                            color = LobbyColors.Accent,
                        )
                    }
                }

                snapshot.search.error != null -> {
                    Text(
                        text = snapshot.search.error!!,
                        style = MaterialTheme.typography.bodySmall,
                        color = LobbyColors.DangerText,
                    )
                }

                query.isNotBlank() && snapshot.search.results.isEmpty() -> {
                    Box(
                        modifier = Modifier.fillMaxWidth().height(120.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = "No messages match \"$query\"",
                            style = MaterialTheme.typography.bodyMedium,
                            color = LobbyColors.MutedForeground,
                        )
                    }
                }

                snapshot.search.results.isNotEmpty() -> {
                    val count = snapshot.search.results.size
                    val suffix = if (snapshot.search.hasMore) "+" else ""
                    Text(
                        text = "$count$suffix ${if (count == 1 && !snapshot.search.hasMore) "match" else "matches"}",
                        style = MaterialTheme.typography.labelSmall,
                        color = LobbyColors.MutedForeground,
                    )
                    LazyColumn(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 380.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        items(snapshot.search.results, key = { it.id }) { msg ->
                            val shape = RoundedCornerShape(LobbyRadius.Control)
                            val body = msg.content.ifBlank { "${msg.attachmentCount} attachment(s)" }
                            val highlighted = remember(body, query) {
                                buildHighlightedSnippet(body, query)
                            }
                            Surface(
                                color = LobbyColors.Muted,
                                shape = shape,
                                border = BorderStroke(1.dp, LobbyColors.Border),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(shape)
                                    .clickable {
                                        haptics(HapticKind.TICK)
                                        onDismiss()
                                        onJumpToMessage(msg.id)
                                    },
                            ) {
                                Column(
                                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                    verticalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        horizontalArrangement = Arrangement.SpaceBetween,
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Text(
                                            text = msg.authorName,
                                            style = MaterialTheme.typography.labelLarge,
                                            color = LobbyColors.Foreground,
                                            fontWeight = FontWeight.SemiBold,
                                        )
                                        Text(
                                            text = listOfNotNull(msg.dayLabel, msg.timeLabel).joinToString(" · "),
                                            style = MaterialTheme.typography.labelSmall,
                                            color = LobbyColors.MutedForeground,
                                        )
                                    }
                                    Text(
                                        text = highlighted,
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = LobbyColors.ChromeSecondary,
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                        }
                        if (snapshot.search.hasMore) {
                            item(key = "__more__") {
                                Box(
                                    modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    TextButton(onClick = onSearchMore) {
                                        Text(
                                            text = if (snapshot.search.loading) "Loading…" else "Load more results",
                                            color = LobbyColors.Accent,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun buildHighlightedSnippet(text: String, rawQuery: String) = buildAnnotatedString {
    val terms = rawQuery.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
    if (terms.isEmpty()) {
        append(text)
        return@buildAnnotatedString
    }
    val lower = text.lowercase()
    val ranges = mutableListOf<IntRange>()
    for (term in terms) {
        val t = term.lowercase()
        var start = 0
        while (start < lower.length) {
            val found = lower.indexOf(t, start)
            if (found < 0) break
            ranges.add(found until (found + t.length))
            start = found + t.length
        }
    }
    if (ranges.isEmpty()) {
        append(text)
        return@buildAnnotatedString
    }
    ranges.sortBy { it.first }
    val merged = mutableListOf<IntRange>()
    for (r in ranges) {
        val last = merged.lastOrNull()
        if (last != null && r.first <= last.last + 1) {
            merged[merged.lastIndex] = last.first..maxOf(last.last, r.last)
        } else {
            merged.add(r)
        }
    }
    var idx = 0
    for (r in merged) {
        if (r.first > idx) append(text.substring(idx, r.first))
        withStyle(
            SpanStyle(
                color = LobbyColors.Foreground,
                background = LobbyColors.Primary.copy(alpha = 0.55f),
                fontWeight = FontWeight.SemiBold,
            ),
        ) {
            append(text.substring(r.first, r.last + 1))
        }
        idx = r.last + 1
    }
    if (idx < text.length) append(text.substring(idx))
}

@Composable
internal fun ImageLightboxOverlay(
    origin: String,
    attachment: MobileAttachment,
    onShare: () -> Unit,
    onSave: () -> Unit,
    onDismiss: () -> Unit,
) {
    val imageLoader = LocalLobbyImageLoader.current
    val haptics = rememberHaptics()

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
                .background(Color(0xCC0B0E17))
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(modifier = Modifier.weight(1f).padding(end = 4.dp)) {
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
                icon = LobbyIcons.Share,
                contentDescription = "Share",
                onClick = {
                    haptics(HapticKind.TICK)
                    onShare()
                },
                containerColor = LobbyColors.Elevated,
                contentColor = LobbyColors.Foreground,
                size = 44.dp,
                iconSize = 20.dp,
            )
            LobbyIconButton(
                icon = LobbyIcons.Download,
                contentDescription = "Save to device",
                onClick = {
                    haptics(HapticKind.CONFIRM)
                    onSave()
                },
                containerColor = LobbyColors.Elevated,
                contentColor = LobbyColors.Foreground,
                size = 44.dp,
                iconSize = 20.dp,
            )
            LobbyIconButton(
                icon = LobbyIcons.Close,
                contentDescription = "Close preview",
                onClick = onDismiss,
                containerColor = LobbyColors.Elevated,
                contentColor = LobbyColors.Foreground,
                size = 44.dp,
                iconSize = 20.dp,
            )
        }
    }
}
