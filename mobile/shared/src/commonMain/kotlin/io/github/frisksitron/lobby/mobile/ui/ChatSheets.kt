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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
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
import uniffi.lobby_ffi.MobileAttachment
import uniffi.lobby_ffi.MobileEmote
import uniffi.lobby_ffi.MobileMessage
import uniffi.lobby_ffi.MobileNotificationLevel
import uniffi.lobby_ffi.MobilePresence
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
    emotes: List<MobileEmote>,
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
                if (emotes.isNotEmpty()) {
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
                                contentDescription = "More emotes",
                                tint = LobbyColors.Accent,
                                modifier = Modifier.size(21.dp),
                            )
                        }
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
                        label = "Copy text",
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
                        label = "Edit message",
                        onClick = {
                            haptics(HapticKind.TICK)
                            onDismiss()
                            onEdit()
                        },
                    )
                    SheetActionRow(
                        icon = LobbyIcons.Trash,
                        label = "Delete message",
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
internal fun MembersAndSettingsSheet(
    snapshot: MobileSessionSnapshot,
    notificationLevel: MobileNotificationLevel,
    onDismiss: () -> Unit,
    onSetNotificationLevel: (MobileNotificationLevel) -> Unit,
    onSetDnd: (Boolean) -> Unit,
    onRename: (String) -> Unit,
    onSignOut: () -> Unit,
    onLeaveLobby: () -> Unit,
) {
    val haptics = rememberHaptics()
    var showRenameDialog by remember { mutableStateOf(false) }
    var showLeaveDialog by remember { mutableStateOf(false) }

    val onlineMembers = remember(snapshot.members) {
        snapshot.members.filter { it.presence != MobilePresence.OFFLINE }
    }
    val offlineMembers = remember(snapshot.members) {
        snapshot.members.filter { it.presence == MobilePresence.OFFLINE }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = LobbyColors.Sheet,
        dragHandle = { SheetDragHandle() },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = snapshot.lobbyName ?: "Lobby",
                    style = MaterialTheme.typography.titleMedium,
                    color = LobbyColors.Foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (snapshot.meUsername != null) {
                    Row(
                        modifier = Modifier
                            .clip(RoundedCornerShape(LobbyRadius.Control))
                            .clickable {
                                haptics(HapticKind.TICK)
                                showRenameDialog = true
                            }
                            .padding(horizontal = 8.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = LobbyIcons.Pencil,
                            contentDescription = "Rename",
                            tint = LobbyColors.MutedForeground,
                            modifier = Modifier.size(14.dp),
                        )
                        Text(
                            text = snapshot.meUsername!!,
                            style = MaterialTheme.typography.labelMedium,
                            color = LobbyColors.ChromeSecondary,
                            maxLines = 1,
                        )
                    }
                }
            }

            // Do Not Disturb (flat row, no card box or filler prose)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Icon(
                        imageVector = LobbyIcons.BellOff,
                        contentDescription = null,
                        tint = if (snapshot.meDnd) LobbyColors.Danger else LobbyColors.MutedForeground,
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        text = "Do Not Disturb",
                        style = MaterialTheme.typography.bodyMedium,
                        color = LobbyColors.Foreground,
                    )
                }
                Switch(
                    checked = snapshot.meDnd,
                    onCheckedChange = {
                        haptics(HapticKind.TOGGLE)
                        onSetDnd(it)
                    },
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = LobbyColors.Foreground,
                        checkedTrackColor = LobbyColors.Danger,
                        uncheckedThumbColor = LobbyColors.Foreground,
                        uncheckedTrackColor = LobbyColors.ElevatedActive,
                        uncheckedBorderColor = Color.Transparent,
                    ),
                )
            }

            // Notifications (flat label + single borderless segmented well)
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 2.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Icon(
                        imageVector = if (notificationLevel == MobileNotificationLevel.MUTED) {
                            LobbyIcons.BellOff
                        } else {
                            LobbyIcons.Bell
                        },
                        contentDescription = null,
                        tint = if (notificationLevel == MobileNotificationLevel.MUTED) {
                            LobbyColors.MutedForeground
                        } else {
                            LobbyColors.Accent
                        },
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        text = "Notifications",
                        style = MaterialTheme.typography.bodyMedium,
                        color = LobbyColors.Foreground,
                    )
                }
                val trackShape = RoundedCornerShape(LobbyRadius.Control)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(trackShape)
                        .background(LobbyColors.Background)
                        .padding(3.dp),
                    horizontalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    val options = listOf(
                        MobileNotificationLevel.MENTIONS to "Mentions",
                        MobileNotificationLevel.ALL to "All",
                        MobileNotificationLevel.MUTED to "Muted",
                    )
                    val segShape = RoundedCornerShape(LobbyRadius.nested(LobbyRadius.Control, 3.dp))
                    options.forEach { (level, label) ->
                        val selected = notificationLevel == level
                        Box(
                            modifier = Modifier
                                .weight(1f)
                                .height(34.dp)
                                .clip(segShape)
                                .background(if (selected) LobbyColors.ElevatedActive else Color.Transparent)
                                .clickable {
                                    if (!selected) {
                                        haptics(HapticKind.TICK)
                                        onSetNotificationLevel(level)
                                    }
                                },
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = label,
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                                color = if (selected) LobbyColors.Foreground else LobbyColors.MutedForeground,
                            )
                        }
                    }
                }
            }

            if (onlineMembers.isNotEmpty() || offlineMembers.isNotEmpty()) {
                HorizontalDivider(color = LobbyColors.Border)

                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 360.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (onlineMembers.isNotEmpty()) {
                        item(key = "__hdr_online__") {
                            SectionEyebrow("ONLINE — ${onlineMembers.size}")
                        }
                        items(onlineMembers, key = { it.id }) { member ->
                            MemberBannerRow(
                                origin = snapshot.origin,
                                member = member,
                                isMe = false,
                                inVoiceGroup = false,
                            )
                        }
                    }
                    if (offlineMembers.isNotEmpty()) {
                        item(key = "__hdr_offline__") {
                            if (onlineMembers.isNotEmpty()) {
                                Spacer(Modifier.height(6.dp))
                            }
                            SectionEyebrow("OFFLINE — ${offlineMembers.size}")
                        }
                        items(offlineMembers, key = { it.id }) { member ->
                            MemberBannerRow(
                                origin = snapshot.origin,
                                member = member,
                                isMe = false,
                                inVoiceGroup = false,
                            )
                        }
                    }
                }
            }

            HorizontalDivider(color = LobbyColors.Border)

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(bottom = 16.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                val actionShape = RoundedCornerShape(LobbyRadius.Control)
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .height(42.dp)
                        .clip(actionShape)
                        .clickable {
                            haptics(HapticKind.TICK)
                            onDismiss()
                            onSignOut()
                        },
                    horizontalArrangement = Arrangement.Center,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = LobbyIcons.LogOut,
                        contentDescription = null,
                        tint = LobbyColors.ChromeSecondary,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(Modifier.width(7.dp))
                    Text(
                        text = "Sign Out",
                        style = MaterialTheme.typography.labelLarge,
                        color = LobbyColors.ChromeSecondary,
                    )
                }
                if (!snapshot.meIsOwner) {
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .height(42.dp)
                            .clip(actionShape)
                            .clickable {
                                haptics(HapticKind.TICK)
                                showLeaveDialog = true
                            },
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = "Leave Lobby",
                            style = MaterialTheme.typography.labelLarge,
                            color = LobbyColors.DangerText,
                        )
                    }
                }
            }
        }
    }

    if (showRenameDialog) {
        var newName by remember { mutableStateOf(snapshot.meUsername.orEmpty()) }
        AlertDialog(
            onDismissRequest = { showRenameDialog = false },
            containerColor = LobbyColors.Popover,
            titleContentColor = LobbyColors.Foreground,
            textContentColor = LobbyColors.ChromeSecondary,
            shape = RoundedCornerShape(LobbyRadius.Surface),
            title = { Text("Change display name", style = MaterialTheme.typography.titleMedium) },
            text = {
                LobbyTextField(
                    value = newName,
                    onValueChange = { newName = it },
                    placeholder = "Your name",
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(
                        onDone = {
                            if (newName.isNotBlank()) {
                                showRenameDialog = false
                                onRename(newName)
                            }
                        },
                    ),
                )
            },
            confirmButton = {
                TextButton(
                    enabled = newName.isNotBlank() && newName.trim() != snapshot.meUsername,
                    onClick = {
                        showRenameDialog = false
                        haptics(HapticKind.CONFIRM)
                        onRename(newName)
                    },
                ) {
                    Text("Save", color = LobbyColors.Accent)
                }
            },
            dismissButton = {
                TextButton(onClick = { showRenameDialog = false }) {
                    Text("Cancel", color = LobbyColors.ChromeSecondary)
                }
            },
        )
    }

    if (showLeaveDialog) {
        AlertDialog(
            onDismissRequest = { showLeaveDialog = false },
            containerColor = LobbyColors.Popover,
            titleContentColor = LobbyColors.Foreground,
            textContentColor = LobbyColors.ChromeSecondary,
            shape = RoundedCornerShape(LobbyRadius.Surface),
            title = { Text("Leave ${snapshot.lobbyName ?: "Lobby"}?", style = MaterialTheme.typography.titleMedium) },
            text = {
                Text(
                    "You will need another Member to Vouch for you if you want to rejoin later.",
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        showLeaveDialog = false
                        onDismiss()
                        haptics(HapticKind.CONFIRM)
                        onLeaveLobby()
                    },
                ) {
                    Text("Leave", color = LobbyColors.Danger)
                }
            },
            dismissButton = {
                TextButton(onClick = { showLeaveDialog = false }) {
                    Text("Cancel", color = LobbyColors.ChromeSecondary)
                }
            },
        )
    }
}

@Composable
private fun SectionEyebrow(label: String) {
    Text(
        text = label,
        style = MaterialTheme.typography.labelSmall,
        color = LobbyColors.MutedForeground,
        letterSpacing = 0.7.sp,
        modifier = Modifier.padding(horizontal = 2.dp, vertical = 2.dp),
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun EmotePickerSheet(
    title: String,
    emotes: List<MobileEmote>,
    onPick: (MobileEmote) -> Unit,
    onDismiss: () -> Unit,
) {
    val haptics = rememberHaptics()
    var filter by remember { mutableStateOf("") }
    val filtered = remember(emotes, filter) {
        val q = filter.trim().lowercase()
        if (q.isEmpty()) emotes else emotes.filter { it.name.lowercase().contains(q) }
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
                text = title,
                style = MaterialTheme.typography.titleMedium,
                color = LobbyColors.Foreground,
            )
            if (emotes.isNotEmpty()) {
                LobbyTextField(
                    value = filter,
                    onValueChange = { filter = it },
                    placeholder = "Search emotes…",
                    leading = {
                        Icon(
                            imageVector = LobbyIcons.Search,
                            contentDescription = null,
                            tint = LobbyColors.MutedForeground,
                            modifier = Modifier.padding(end = 8.dp).size(18.dp),
                        )
                    },
                )
            }
            if (filtered.isEmpty()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(140.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterVertically),
                ) {
                    Text(
                        text = if (emotes.isEmpty()) "No 7TV emotes in this Lobby yet" else "No matching emotes",
                        style = MaterialTheme.typography.titleSmall,
                        color = LobbyColors.Foreground,
                    )
                    if (emotes.isEmpty()) {
                        Text(
                            text = "Add emotes from the desktop app to use them here.",
                            style = MaterialTheme.typography.bodySmall,
                            color = LobbyColors.MutedForeground,
                        )
                    }
                }
            } else {
                LazyVerticalGrid(
                    columns = GridCells.Adaptive(minSize = 72.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 320.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    items(filtered, key = { it.sevenTvId }) { emote ->
                        val shape = RoundedCornerShape(LobbyRadius.Control)
                        Column(
                            modifier = Modifier
                                .clip(shape)
                                .background(LobbyColors.Muted)
                                .border(1.dp, LobbyColors.Border, shape)
                                .clickable {
                                    haptics(HapticKind.TICK)
                                    onPick(emote)
                                    onDismiss()
                                }
                                .padding(horizontal = 6.dp, vertical = 10.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            EmoteImage(emote = emote, height = 34.dp)
                            Text(
                                text = emote.name,
                                style = MaterialTheme.typography.labelSmall,
                                color = LobbyColors.MutedForeground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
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
                onValueChange = {
                    query = it
                    onSearch(it)
                },
                placeholder = "Search messages…",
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
                    LazyColumn(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 380.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        items(snapshot.search.results, key = { it.id }) { msg ->
                            val shape = RoundedCornerShape(LobbyRadius.Control)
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
                                        text = msg.content.ifBlank { "${msg.attachmentCount} attachment(s)" },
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
