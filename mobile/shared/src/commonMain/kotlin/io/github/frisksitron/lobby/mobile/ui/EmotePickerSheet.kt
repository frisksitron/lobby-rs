package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.frisksitron.lobby.mobile.HapticKind
import io.github.frisksitron.lobby.mobile.rememberHaptics
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import kotlinx.coroutines.delay
import uniffi.lobby_ffi.MobileEmote
import uniffi.lobby_ffi.MobileSevenTvEmote

private enum class PickerTab(val label: String) {
    ALL("All"),
    SEVENTV("7TV"),
    SMILEYS("😀"),
    GESTURES("👋"),
    HEARTS("❤️"),
    OBJECTS("🎉"),
    NATURE("🐶"),
}

/**
 * Unified Emoji & 7TV Emote picker matching desktop `components/emotes/picker.rs`, plus an inline
 * "Add from 7TV" mode to search, paste 7TV URLs/sets, add, and remove Lobby 7TV emotes.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun UnifiedEmotePickerSheet(
    title: String,
    emotes: List<MobileEmote>,
    activeEmojis: Set<String> = emptySet(),
    sevenTvResults: List<MobileSevenTvEmote>,
    sevenTvLoading: Boolean,
    sevenTvError: String?,
    sevenTvSetName: String?,
    onPickUnicode: (String) -> Unit,
    onPickEmote: (MobileEmote) -> Unit,
    onSearchSevenTv: (String) -> Unit,
    onAddSevenTvEmote: (MobileSevenTvEmote) -> Unit,
    onRemoveEmote: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val haptics = rememberHaptics()
    var filter by remember { mutableStateOf("") }
    var activeTab by remember { mutableStateOf(PickerTab.ALL) }
    var addMode by remember { mutableStateOf(false) }
    var manageMode by remember { mutableStateOf(false) }
    var sevenTvQuery by remember { mutableStateOf("") }

    LaunchedEffect(addMode, sevenTvQuery) {
        if (!addMode) return@LaunchedEffect
        if (sevenTvQuery.isNotBlank()) {
            delay(250L)
        }
        onSearchSevenTv(sevenTvQuery)
    }

    val existingIds = remember(emotes) { emotes.map { it.sevenTvId }.toSet() }
    val q = filter.trim().lowercase()
    val filtered7tv = remember(emotes, q) {
        if (q.isEmpty()) emotes else emotes.filter { it.name.lowercase().contains(q) }
    }
    val visibleCategories = remember(activeTab, q) {
        val cats = when (activeTab) {
            PickerTab.ALL -> EmojiCategory.entries
            PickerTab.SEVENTV -> emptyList()
            PickerTab.SMILEYS -> listOf(EmojiCategory.SMILEYS)
            PickerTab.GESTURES -> listOf(EmojiCategory.GESTURES)
            PickerTab.HEARTS -> listOf(EmojiCategory.HEARTS)
            PickerTab.OBJECTS -> listOf(EmojiCategory.OBJECTS)
            PickerTab.NATURE -> listOf(EmojiCategory.NATURE)
        }
        cats.mapNotNull { cat ->
            val hits = if (q.isEmpty()) cat.entries else cat.entries.filter { it.matches(q) }
            if (hits.isEmpty()) null else cat to hits
        }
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
                .padding(horizontal = 16.dp)
                .padding(bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = if (addMode) "Add from 7TV" else title,
                    style = MaterialTheme.typography.titleMedium,
                    color = LobbyColors.Foreground,
                )
                Row(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (!addMode && emotes.isNotEmpty() && (activeTab == PickerTab.ALL || activeTab == PickerTab.SEVENTV)) {
                        TextButton(onClick = { manageMode = !manageMode }) {
                            Text(
                                text = if (manageMode) "Done" else "Manage",
                                color = LobbyColors.ChromeSecondary,
                            )
                        }
                    }
                    TextButton(
                        onClick = {
                            haptics(HapticKind.TICK)
                            addMode = !addMode
                            manageMode = false
                        },
                    ) {
                        Text(
                            text = if (addMode) "Back" else "+ Add 7TV",
                            color = LobbyColors.Accent,
                        )
                    }
                }
            }

            if (addMode) {
                LobbyTextField(
                    value = sevenTvQuery,
                    onValueChange = { sevenTvQuery = it },
                    placeholder = "Search 7TV or paste 7TV URL / set…",
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { onSearchSevenTv(sevenTvQuery) }),
                    leading = {
                        Icon(
                            imageVector = LobbyIcons.Search,
                            contentDescription = null,
                            tint = LobbyColors.MutedForeground,
                            modifier = Modifier.padding(end = 8.dp).size(18.dp),
                        )
                    },
                )
                if (sevenTvSetName != null) {
                    Text(
                        text = "Emote set: $sevenTvSetName (${sevenTvResults.size})",
                        style = MaterialTheme.typography.labelMedium,
                        color = LobbyColors.Accent,
                    )
                }
                when {
                    sevenTvLoading -> Box(
                        modifier = Modifier.fillMaxWidth().height(180.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(24.dp),
                            strokeWidth = 2.dp,
                            color = LobbyColors.Accent,
                        )
                    }

                    sevenTvError != null -> Box(
                        modifier = Modifier.fillMaxWidth().height(120.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = sevenTvError,
                            style = MaterialTheme.typography.bodyMedium,
                            color = LobbyColors.DangerText,
                        )
                    }

                    sevenTvResults.isEmpty() -> Box(
                        modifier = Modifier.fillMaxWidth().height(120.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = "No matching 7TV emotes",
                            style = MaterialTheme.typography.bodyMedium,
                            color = LobbyColors.MutedForeground,
                        )
                    }

                    else -> LazyVerticalGrid(
                        columns = GridCells.Adaptive(minSize = 84.dp),
                        modifier = Modifier.fillMaxWidth().heightIn(max = 360.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        items(sevenTvResults, key = { it.sevenTvId }) { item ->
                            val alreadyInLobby = item.sevenTvId in existingIds
                            val shape = RoundedCornerShape(LobbyRadius.Control)
                            Column(
                                modifier = Modifier
                                    .clip(shape)
                                    .background(if (alreadyInLobby) LobbyColors.AccentSubtle else LobbyColors.Muted)
                                    .border(
                                        1.dp,
                                        if (alreadyInLobby) LobbyColors.Accent.copy(alpha = 0.50f) else LobbyColors.Border,
                                        shape,
                                    )
                                    .clickable(enabled = !alreadyInLobby) {
                                        haptics(HapticKind.CONFIRM)
                                        onAddSevenTvEmote(item)
                                    }
                                    .padding(horizontal = 6.dp, vertical = 8.dp),
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                EmoteImage(
                                    sevenTvId = item.sevenTvId,
                                    name = item.name,
                                    width = item.width.toInt(),
                                    height = item.height.toInt(),
                                    targetHeight = 34.dp,
                                )
                                Text(
                                    text = item.sanitizedName ?: item.name,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = LobbyColors.Foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = if (alreadyInLobby) "Added" else "Add",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = if (alreadyInLobby) LobbyColors.Success else LobbyColors.Accent,
                                )
                            }
                        }
                    }
                }
            } else {
                LobbyTextField(
                    value = filter,
                    onValueChange = { filter = it },
                    placeholder = "Search emoji & 7TV emotes…",
                    leading = {
                        Icon(
                            imageVector = LobbyIcons.Search,
                            contentDescription = null,
                            tint = LobbyColors.MutedForeground,
                            modifier = Modifier.padding(end = 8.dp).size(18.dp),
                        )
                    },
                    trailing = if (filter.isNotEmpty()) {
                        {
                            LobbyIconButton(
                                icon = LobbyIcons.Close,
                                contentDescription = "Clear search",
                                onClick = { filter = "" },
                                size = 34.dp,
                                iconSize = 16.dp,
                            )
                        }
                    } else {
                        null
                    },
                )

                // Category tab strip matching desktop (`All`, `7TV`, and 5 Unicode categories)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    PickerTab.entries.forEach { tab ->
                        val selected = activeTab == tab
                        val shape = RoundedCornerShape(LobbyRadius.Control)
                        Surface(
                            color = if (selected) LobbyColors.Primary else LobbyColors.Muted,
                            shape = shape,
                            border = BorderStroke(
                                1.dp,
                                if (selected) Color.White.copy(alpha = 0.14f) else LobbyColors.Border,
                            ),
                            modifier = Modifier
                                .clip(shape)
                                .clickable {
                                    haptics(HapticKind.TICK)
                                    activeTab = tab
                                },
                        ) {
                            Text(
                                text = tab.label,
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                                color = if (selected) LobbyColors.Foreground else LobbyColors.ChromeSecondary,
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                            )
                        }
                    }
                }

                val show7tv = activeTab == PickerTab.ALL || activeTab == PickerTab.SEVENTV
                val nothingFound = (!show7tv || filtered7tv.isEmpty()) && visibleCategories.isEmpty()

                if (nothingFound) {
                    Column(
                        modifier = Modifier.fillMaxWidth().height(140.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterVertically),
                    ) {
                        Text(
                            text = if (activeTab == PickerTab.SEVENTV && emotes.isEmpty()) {
                                "No 7TV emotes in this Lobby yet"
                            } else {
                                "No matching emoji or emotes"
                            },
                            style = MaterialTheme.typography.titleSmall,
                            color = LobbyColors.Foreground,
                        )
                        if (activeTab == PickerTab.SEVENTV && emotes.isEmpty()) {
                            Text(
                                text = "Tap + Add 7TV above to search or paste a 7TV link.",
                                style = MaterialTheme.typography.bodySmall,
                                color = LobbyColors.MutedForeground,
                            )
                        }
                    }
                } else {
                    LazyVerticalGrid(
                        columns = GridCells.Adaptive(minSize = 54.dp),
                        modifier = Modifier.fillMaxWidth().heightIn(max = 360.dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        if (show7tv && filtered7tv.isNotEmpty()) {
                            item(key = "__hdr_7tv__", span = { GridItemSpan(maxLineSpan) }) {
                                Text(
                                    text = "7TV EMOTES — ${filtered7tv.size}",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = LobbyColors.MutedForeground,
                                    letterSpacing = 0.7.sp,
                                    modifier = Modifier.padding(top = 4.dp, bottom = 2.dp),
                                )
                            }
                            items(filtered7tv, key = { "7tv_${it.sevenTvId}" }) { emote ->
                                val reactionKey = "7tv:${emote.sevenTvId}"
                                val active = reactionKey in activeEmojis
                                val shape = RoundedCornerShape(LobbyRadius.Control)
                                Box(
                                    modifier = Modifier
                                        .clip(shape)
                                        .background(if (active) LobbyColors.AccentSubtle else LobbyColors.Muted)
                                        .border(
                                            1.dp,
                                            if (active) LobbyColors.Accent.copy(alpha = 0.65f) else LobbyColors.Border,
                                            shape,
                                        )
                                        .clickable {
                                            haptics(HapticKind.TICK)
                                            if (manageMode) {
                                                onRemoveEmote(emote.name)
                                            } else {
                                                onPickEmote(emote)
                                                onDismiss()
                                            }
                                        }
                                        .padding(horizontal = 4.dp, vertical = 7.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Column(
                                        horizontalAlignment = Alignment.CenterHorizontally,
                                        verticalArrangement = Arrangement.spacedBy(3.dp),
                                    ) {
                                        EmoteImage(emote = emote, height = 30.dp)
                                        Text(
                                            text = if (manageMode) "Remove" else emote.name,
                                            style = MaterialTheme.typography.labelSmall,
                                            color = if (manageMode) LobbyColors.DangerText else LobbyColors.MutedForeground,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                            }
                        }

                        visibleCategories.forEach { (category, entries) ->
                            item(key = "__hdr_${category.id}__", span = { GridItemSpan(maxLineSpan) }) {
                                Text(
                                    text = category.label.uppercase(),
                                    style = MaterialTheme.typography.labelSmall,
                                    color = LobbyColors.MutedForeground,
                                    letterSpacing = 0.7.sp,
                                    modifier = Modifier.padding(top = 8.dp, bottom = 2.dp),
                                )
                            }
                            items(entries, key = { "${category.id}_${it.glyph}" }) { entry ->
                                val active = entry.glyph in activeEmojis
                                val shape = RoundedCornerShape(LobbyRadius.Control)
                                Box(
                                    modifier = Modifier
                                        .height(48.dp)
                                        .clip(shape)
                                        .background(if (active) LobbyColors.AccentSubtle else LobbyColors.Muted)
                                        .border(
                                            1.dp,
                                            if (active) LobbyColors.Accent.copy(alpha = 0.65f) else Color.Transparent,
                                            shape,
                                        )
                                        .clickable {
                                            haptics(HapticKind.TICK)
                                            onPickUnicode(entry.glyph)
                                            onDismiss()
                                        },
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(text = entry.glyph, fontSize = 24.sp)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
