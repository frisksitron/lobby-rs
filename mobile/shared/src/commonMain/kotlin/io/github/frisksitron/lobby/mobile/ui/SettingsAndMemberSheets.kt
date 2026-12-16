package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.frisksitron.lobby.mobile.HapticKind
import io.github.frisksitron.lobby.mobile.PickResult
import io.github.frisksitron.lobby.mobile.decodeImageBitmap
import io.github.frisksitron.lobby.mobile.model.rememberBannerBitmap
import io.github.frisksitron.lobby.mobile.rememberHaptics
import io.github.frisksitron.lobby.mobile.rememberImageOnlyPicker
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import uniffi.lobby_ffi.MobileMember
import uniffi.lobby_ffi.MobileNoiseEngine
import uniffi.lobby_ffi.MobileNotificationLevel
import uniffi.lobby_ffi.MobilePresence
import uniffi.lobby_ffi.MobileSessionSnapshot
import uniffi.lobby_ffi.MobileVoicePhase
import uniffi.lobby_ffi.MobileVoiceSettings
import kotlin.math.roundToInt

private enum class HubTab(val label: String) {
    MEMBERS("Members"),
    SETTINGS("Settings"),
}

private enum class NoiseChoice(val label: String) {
    OFF("Off"),
    GENTLE("Gentle"),
    STANDARD("Standard"),
    STRONG("Strong"),
}

private enum class CompressorChoice(val label: String) {
    OFF("Off"),
    STANDARD("Standard"),
    STRONG("Strong"),
}

private const val COMPRESSOR_STANDARD_AMOUNT: UByte = 50u
private const val COMPRESSOR_STRONG_AMOUNT: UByte = 80u
private const val COMPRESSOR_STRONG_FROM: UByte = 65u

private enum class BannerTarget { PROFILE, LOBBY }

private data class PendingBannerCrop(
    val target: BannerTarget,
    val bytes: ByteArray,
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MembersAndSettingsSheet(
    snapshot: MobileSessionSnapshot,
    notificationLevel: MobileNotificationLevel,
    voiceSettings: MobileVoiceSettings,
    onDismiss: () -> Unit,
    onMemberClick: (MobileMember) -> Unit,
    onSetNotificationLevel: (MobileNotificationLevel) -> Unit,
    onUpdateVoiceSettings: (MobileVoiceSettings) -> Unit,
    onSetDnd: (Boolean) -> Unit,
    onRename: (String) -> Unit,
    onUploadProfileBanner: (ByteArray, Float, Float, Float) -> Unit,
    onRemoveProfileBanner: () -> Unit,
    onUploadLobbyBanner: (ByteArray, Float, Float, Float) -> Unit,
    onRemoveLobbyBanner: () -> Unit,
    onSignOut: () -> Unit,
    onLeaveLobby: () -> Unit,
    onHandOverAndLeave: (String) -> Unit,
    onShowToast: (String) -> Unit,
) {
    val haptics = rememberHaptics()
    var activeTab by remember { mutableStateOf(HubTab.MEMBERS) }
    var showRenameDialog by remember { mutableStateOf(false) }
    var showLeaveDialog by remember { mutableStateOf(false) }
    var pendingCrop by remember { mutableStateOf<PendingBannerCrop?>(null) }
    var pickingFor by remember { mutableStateOf(BannerTarget.PROFILE) }

    val pickBannerImage = rememberImageOnlyPicker { result ->
        when (result) {
            is PickResult.Ok -> pendingCrop = PendingBannerCrop(pickingFor, result.attachment.bytes)
            is PickResult.TooLarge -> onShowToast("Image is too large (max 25 MB)")
            PickResult.Unreadable -> onShowToast("Could not read that image")
        }
    }

    val onlineMembers = remember(snapshot.members) {
        snapshot.members.filter { it.presence != MobilePresence.OFFLINE }
    }
    val offlineMembers = remember(snapshot.members) {
        snapshot.members.filter { it.presence == MobilePresence.OFFLINE }
    }
    val meMember = remember(snapshot.members, snapshot.meId) {
        snapshot.members.firstOrNull { it.id == snapshot.meId }
    }
    val otherMembers = remember(snapshot.members, snapshot.meId) {
        snapshot.members.filter { it.id != snapshot.meId }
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
                .padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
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
                if (snapshot.meEmail != null) {
                    Text(
                        text = snapshot.meEmail!!,
                        style = MaterialTheme.typography.labelSmall,
                        color = LobbyColors.MutedForeground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            LobbyRadioSwitch(
                options = listOf(
                    HubTab.MEMBERS to "Members (${snapshot.members.size})",
                    HubTab.SETTINGS to "Settings",
                ),
                selected = activeTab,
                onSelect = {
                    haptics(HapticKind.TICK)
                    activeTab = it
                },
            )

            if (activeTab == HubTab.MEMBERS) {
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 440.dp),
                    verticalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    if (onlineMembers.isNotEmpty()) {
                        item(key = "__hdr_online__") {
                            SettingsEyebrow("ONLINE — ${onlineMembers.size}")
                        }
                        items(onlineMembers, key = { it.id }) { member ->
                            MemberBannerRow(
                                origin = snapshot.origin,
                                member = member,
                                isMe = member.id == snapshot.meId,
                                inVoiceGroup = false,
                                screenShareEnabled = snapshot.capabilities.screenShare,
                                onClick = {
                                    haptics(HapticKind.TICK)
                                    onDismiss()
                                    onMemberClick(member)
                                },
                            )
                        }
                    }
                    if (offlineMembers.isNotEmpty()) {
                        item(key = "__hdr_offline__") {
                            if (onlineMembers.isNotEmpty()) Spacer(Modifier.height(6.dp))
                            SettingsEyebrow("OFFLINE — ${offlineMembers.size}")
                        }
                        items(offlineMembers, key = { it.id }) { member ->
                            MemberBannerRow(
                                origin = snapshot.origin,
                                member = member,
                                isMe = member.id == snapshot.meId,
                                inVoiceGroup = false,
                                screenShareEnabled = snapshot.capabilities.screenShare,
                                onClick = {
                                    haptics(HapticKind.TICK)
                                    onDismiss()
                                    onMemberClick(member)
                                },
                            )
                        }
                    }
                }
            } else {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 480.dp)
                        .verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    // Profile: 6:1 banner preview + Change / Remove + Rename + DND
                    SettingsEyebrow("PROFILE")
                    val myBanner = rememberBannerBitmap(snapshot.origin, meMember?.avatarBlobId)
                    val bannerShape = RoundedCornerShape(LobbyRadius.Page)
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .aspectRatio(6f)
                            .clip(bannerShape),
                    ) {
                        FullBleedBannerBackdrop(
                            bitmap = myBanner,
                            cornerRadius = LobbyRadius.Page,
                            modifier = Modifier.fillMaxSize(),
                        )
                        Row(
                            modifier = Modifier
                                .fillMaxSize()
                                .padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            PresenceDot(
                                presence = meMember?.presence ?: MobilePresence.ONLINE,
                                size = 9.dp,
                                cutout = LobbyColors.BannerDefault,
                            )
                            BannerShadowedText(
                                text = snapshot.meUsername ?: "You",
                                style = MaterialTheme.typography.titleSmall,
                                color = LobbyColors.Foreground,
                                modifier = Modifier.weight(1f),
                            )
                        }
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .border(1.dp, Color.White.copy(alpha = 0.12f), bannerShape),
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        CompactActionButton(
                            label = "Change banner",
                            onClick = {
                                haptics(HapticKind.TICK)
                                pickingFor = BannerTarget.PROFILE
                                pickBannerImage()
                            },
                            modifier = Modifier.weight(1f),
                        )
                        if (meMember?.avatarBlobId != null) {
                            CompactActionButton(
                                label = "Remove",
                                danger = true,
                                onClick = {
                                    haptics(HapticKind.TICK)
                                    onRemoveProfileBanner()
                                },
                            )
                        }
                        CompactActionButton(
                            label = "Rename",
                            onClick = {
                                haptics(HapticKind.TICK)
                                showRenameDialog = true
                            },
                        )
                    }

                    SettingsSwitchRow(
                        icon = LobbyIcons.BellOff,
                        label = "Do Not Disturb",
                        checked = snapshot.meDnd,
                        onCheckedChange = {
                            haptics(HapticKind.TOGGLE)
                            onSetDnd(it)
                        },
                    )

                    HorizontalDivider(color = LobbyColors.Border)

                    // Notifications (desktop RadioSwitch matching `0f49a6f`)
                    SettingsEyebrow("NOTIFICATIONS")
                    LobbyRadioSwitch(
                        options = listOf(
                            MobileNotificationLevel.MENTIONS to "Mentions & replies",
                            MobileNotificationLevel.ALL to "All Messages",
                            MobileNotificationLevel.MUTED to "Muted",
                        ),
                        selected = notificationLevel,
                        onSelect = {
                            haptics(HapticKind.TICK)
                            onSetNotificationLevel(it)
                        },
                    )

                    if (!snapshot.capabilities.push) {
                        Text(
                            text = "Background push notifications are not enabled on this Lobby.",
                            style = MaterialTheme.typography.labelSmall,
                            color = LobbyColors.MutedForeground,
                        )
                    }

                    if (snapshot.capabilities.voice) {
                        HorizontalDivider(color = LobbyColors.Border)

                        // Voice DSP settings (live mid-call via shared DspControl) + Voice stats
                        SettingsEyebrow("VOICE")
                    SettingsSwitchRow(
                        icon = LobbyIcons.Volume2,
                        label = "Cancel echo from speakers",
                        checked = voiceSettings.echoCancellation,
                        onCheckedChange = {
                            haptics(HapticKind.TOGGLE)
                            onUpdateVoiceSettings(voiceSettings.copy(echoCancellation = it))
                        },
                    )

                    val currentNoise = if (!voiceSettings.noiseSuppression) {
                        NoiseChoice.OFF
                    } else {
                        when (voiceSettings.noiseEngine) {
                            MobileNoiseEngine.GENTLE -> NoiseChoice.GENTLE
                            MobileNoiseEngine.STANDARD -> NoiseChoice.STANDARD
                            MobileNoiseEngine.STRONG -> NoiseChoice.STRONG
                        }
                    }
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            text = "Reduce background noise",
                            style = MaterialTheme.typography.bodyMedium,
                            color = LobbyColors.Foreground,
                        )
                        LobbyRadioSwitch(
                            options = NoiseChoice.entries.map { it to it.label },
                            selected = currentNoise,
                            onSelect = { choice ->
                                haptics(HapticKind.TICK)
                                val next = when (choice) {
                                    NoiseChoice.OFF -> voiceSettings.copy(noiseSuppression = false)
                                    NoiseChoice.GENTLE -> voiceSettings.copy(
                                        noiseSuppression = true,
                                        noiseEngine = MobileNoiseEngine.GENTLE,
                                    )
                                    NoiseChoice.STANDARD -> voiceSettings.copy(
                                        noiseSuppression = true,
                                        noiseEngine = MobileNoiseEngine.STANDARD,
                                    )
                                    NoiseChoice.STRONG -> voiceSettings.copy(
                                        noiseSuppression = true,
                                        noiseEngine = MobileNoiseEngine.STRONG,
                                    )
                                }
                                onUpdateVoiceSettings(next)
                            },
                        )
                    }

                    val currentCompressor = when {
                        !voiceSettings.compressor -> CompressorChoice.OFF
                        voiceSettings.compressorAmount < COMPRESSOR_STRONG_FROM -> CompressorChoice.STANDARD
                        else -> CompressorChoice.STRONG
                    }
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            text = "Even out loud and quiet speech",
                            style = MaterialTheme.typography.bodyMedium,
                            color = LobbyColors.Foreground,
                        )
                        LobbyRadioSwitch(
                            options = CompressorChoice.entries.map { it to it.label },
                            selected = currentCompressor,
                            onSelect = { choice ->
                                haptics(HapticKind.TICK)
                                val next = when (choice) {
                                    CompressorChoice.OFF -> voiceSettings.copy(compressor = false)
                                    CompressorChoice.STANDARD -> voiceSettings.copy(
                                        compressor = true,
                                        compressorAmount = COMPRESSOR_STANDARD_AMOUNT,
                                    )
                                    CompressorChoice.STRONG -> voiceSettings.copy(
                                        compressor = true,
                                        compressorAmount = COMPRESSOR_STRONG_AMOUNT,
                                    )
                                }
                                onUpdateVoiceSettings(next)
                            },
                        )
                    }

                    if (snapshot.voice.phase != MobileVoicePhase.IDLE) {
                        val rtt = snapshot.voice.rttMs?.let { "${it} ms" } ?: "—"
                        val path = snapshot.voice.mediaPath ?: "Connecting"
                        Text(
                            text = "Voice connection: $path · RTT $rtt",
                            style = MaterialTheme.typography.labelSmall,
                            color = LobbyColors.MutedForeground,
                        )
                    }
                    }

                    // Owner Lobby banner controls
                    if (snapshot.meIsOwner) {
                        HorizontalDivider(color = LobbyColors.Border)
                        SettingsEyebrow("LOBBY BANNER")
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            CompactActionButton(
                                label = "Change Lobby banner",
                                onClick = {
                                    haptics(HapticKind.TICK)
                                    pickingFor = BannerTarget.LOBBY
                                    pickBannerImage()
                                },
                                modifier = Modifier.weight(1f),
                            )
                            if (snapshot.lobbyIconBlobId != null) {
                                CompactActionButton(
                                    label = "Remove",
                                    danger = true,
                                    onClick = {
                                        haptics(HapticKind.TICK)
                                        onRemoveLobbyBanner()
                                    },
                                )
                            }
                        }
                    }

                    HorizontalDivider(color = LobbyColors.Border)

                    // Account actions: Sign out + Leave Lobby (including owner hand-over)
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        CompactActionButton(
                            label = "Sign out",
                            onClick = {
                                haptics(HapticKind.TICK)
                                onDismiss()
                                onSignOut()
                            },
                            modifier = Modifier.weight(1f),
                        )
                        val canLeave = !snapshot.meIsOwner || otherMembers.isNotEmpty()
                        if (canLeave) {
                            CompactActionButton(
                                label = "Leave Lobby",
                                danger = true,
                                onClick = {
                                    haptics(HapticKind.TICK)
                                    showLeaveDialog = true
                                },
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }
            }
        }
    }

    pendingCrop?.let { crop ->
        BannerCropDialog(
            title = if (crop.target == BannerTarget.PROFILE) "Frame profile banner" else "Frame Lobby banner",
            bytes = crop.bytes,
            onConfirm = { zoom, panX, panY ->
                pendingCrop = null
                if (crop.target == BannerTarget.PROFILE) {
                    onUploadProfileBanner(crop.bytes, zoom, panX, panY)
                } else {
                    onUploadLobbyBanner(crop.bytes, zoom, panX, panY)
                }
            },
            onDismiss = { pendingCrop = null },
        )
    }

    if (showRenameDialog) {
        var newName by remember { mutableStateOf(snapshot.meUsername.orEmpty()) }
        AlertDialog(
            onDismissRequest = { showRenameDialog = false },
            containerColor = LobbyColors.Popover,
            titleContentColor = LobbyColors.Foreground,
            textContentColor = LobbyColors.ChromeSecondary,
            shape = RoundedCornerShape(LobbyRadius.Overlay),
            title = { Text("Change display name", style = MaterialTheme.typography.titleMedium) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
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
                    Text(
                        text = "Letters, numbers, underscores, and hyphens (2–32 characters).",
                        style = MaterialTheme.typography.labelSmall,
                        color = LobbyColors.MutedForeground,
                    )
                }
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
        if (snapshot.meIsOwner) {
            var selectedNewOwner by remember { mutableStateOf(otherMembers.firstOrNull()?.id) }
            AlertDialog(
                onDismissRequest = { showLeaveDialog = false },
                containerColor = LobbyColors.Popover,
                titleContentColor = LobbyColors.Foreground,
                textContentColor = LobbyColors.ChromeSecondary,
                shape = RoundedCornerShape(LobbyRadius.Overlay),
                title = { Text("Hand over ownership & leave", style = MaterialTheme.typography.titleMedium) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            text = "Choose a new owner before leaving ${snapshot.lobbyName ?: "this Lobby"}. Your Messages stay. You can Ask to Join again.",
                            style = MaterialTheme.typography.bodySmall,
                        )
                        LazyColumn(
                            modifier = Modifier.fillMaxWidth().heightIn(max = 220.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            items(otherMembers, key = { it.id }) { m ->
                                val selected = selectedNewOwner == m.id
                                val shape = RoundedCornerShape(LobbyRadius.Control)
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(shape)
                                        .background(if (selected) LobbyColors.Primary else LobbyColors.Muted)
                                        .clickable { selectedNewOwner = m.id }
                                        .padding(horizontal = 12.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Text(
                                        text = m.username,
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = LobbyColors.Foreground,
                                    )
                                    if (selected) {
                                        Icon(
                                            imageVector = LobbyIcons.Check,
                                            contentDescription = null,
                                            tint = LobbyColors.Foreground,
                                            modifier = Modifier.size(16.dp),
                                        )
                                    }
                                }
                            }
                        }
                    }
                },
                confirmButton = {
                    TextButton(
                        enabled = selectedNewOwner != null,
                        onClick = {
                            val target = selectedNewOwner ?: return@TextButton
                            showLeaveDialog = false
                            onDismiss()
                            haptics(HapticKind.CONFIRM)
                            onHandOverAndLeave(target)
                        },
                    ) {
                        Text("Hand over & leave", color = LobbyColors.Danger)
                    }
                },
                dismissButton = {
                    TextButton(onClick = { showLeaveDialog = false }) {
                        Text("Cancel", color = LobbyColors.ChromeSecondary)
                    }
                },
            )
        } else {
            AlertDialog(
                onDismissRequest = { showLeaveDialog = false },
                containerColor = LobbyColors.Popover,
                titleContentColor = LobbyColors.Foreground,
                textContentColor = LobbyColors.ChromeSecondary,
                shape = RoundedCornerShape(LobbyRadius.Overlay),
                title = { Text("Leave ${snapshot.lobbyName ?: "Lobby"}?", style = MaterialTheme.typography.titleMedium) },
                text = {
                    Text(
                        "Your Messages stay. You can Ask to Join again.",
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
}

/**
 * Interactive 6:1 banner framing dialog (pinch/zoom + drag pan), uploading via `lobby-client`'s
 * canonical 720x120 `BannerSource::encode_jpeg`.
 */
@Composable
private fun BannerCropDialog(
    title: String,
    bytes: ByteArray,
    onConfirm: (zoom: Float, panX: Float, panY: Float) -> Unit,
    onDismiss: () -> Unit,
) {
    val bitmap = remember(bytes) { decodeImageBitmap(bytes) }
    var zoom by remember { mutableFloatStateOf(1f) }
    var panX by remember { mutableFloatStateOf(0f) }
    var panY by remember { mutableFloatStateOf(0f) }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = LobbyColors.Popover,
        titleContentColor = LobbyColors.Foreground,
        textContentColor = LobbyColors.ChromeSecondary,
        shape = RoundedCornerShape(LobbyRadius.Overlay),
        title = { Text(title, style = MaterialTheme.typography.titleMedium) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                val shape = RoundedCornerShape(LobbyRadius.Page)
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .aspectRatio(6f)
                        .clip(shape)
                        .background(LobbyColors.BannerDefault)
                        .pointerInput(Unit) {
                            detectTransformGestures { _, pan, gestureZoom, _ ->
                                val nextZoom = (zoom * gestureZoom).coerceIn(1f, 3f)
                                zoom = nextZoom
                                panX = (panX + pan.x / 200f).coerceIn(-1f, 1f)
                                panY = (panY + pan.y / 60f).coerceIn(-1f, 1f)
                            }
                        }
                        .border(1.dp, Color.White.copy(alpha = 0.16f), shape),
                ) {
                    if (bitmap != null) {
                        Image(
                            bitmap = bitmap,
                            contentDescription = null,
                            contentScale = ContentScale.Crop,
                            modifier = Modifier
                                .fillMaxSize()
                                .graphicsLayer {
                                    scaleX = zoom
                                    scaleY = zoom
                                    translationX = panX * size.width * 0.25f
                                    translationY = panY * size.height * 0.5f
                                },
                        )
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "Zoom",
                        style = MaterialTheme.typography.labelSmall,
                        color = LobbyColors.MutedForeground,
                    )
                    Slider(
                        value = zoom,
                        onValueChange = { zoom = it },
                        valueRange = 1f..3f,
                        colors = SliderDefaults.colors(
                            thumbColor = LobbyColors.Accent,
                            activeTrackColor = LobbyColors.Primary,
                            inactiveTrackColor = LobbyColors.Elevated,
                        ),
                        modifier = Modifier.weight(1f),
                    )
                    Text(
                        text = "${(zoom * 100).roundToInt()}%",
                        style = MaterialTheme.typography.labelSmall,
                        color = LobbyColors.ChromeSecondary,
                    )
                }
                Text(
                    text = "Drag the banner to position it. Cropped to 6:1 (720×120).",
                    style = MaterialTheme.typography.labelSmall,
                    color = LobbyColors.MutedForeground,
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { onConfirm(zoom, panX, panY) }) {
                Text("Save", color = LobbyColors.Accent)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("Cancel", color = LobbyColors.ChromeSecondary)
            }
        },
    )
}

/**
 * Member Card sheet: 6:1 banner header, owner pill, persisted per-member Voice volume slider,
 * and owner management actions (Make owner / Remove Member).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MemberCardSheet(
    origin: String,
    member: MobileMember,
    isMe: Boolean,
    meIsOwner: Boolean,
    ownerActing: Boolean,
    voiceEnabled: Boolean = true,
    onSetVolume: (Int) -> Unit,
    onMakeOwner: () -> Unit,
    onRemoveMember: () -> Unit,
    onDismiss: () -> Unit,
) {
    val haptics = rememberHaptics()
    var sliderVolume by remember(member.id, member.volumePercent) {
        mutableIntStateOf(member.volumePercent.toInt())
    }
    var confirmMakeOwner by remember { mutableStateOf(false) }
    var confirmRemove by remember { mutableStateOf(false) }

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
                .padding(bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            val banner = rememberBannerBitmap(origin, member.avatarBlobId)
            val shape = RoundedCornerShape(LobbyRadius.Page)
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .aspectRatio(6f)
                    .clip(shape),
            ) {
                FullBleedBannerBackdrop(
                    bitmap = banner,
                    cornerRadius = LobbyRadius.Page,
                    modifier = Modifier.fillMaxSize(),
                )
                Row(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(horizontal = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    PresenceDot(
                        presence = member.presence,
                        size = 10.dp,
                        cutout = LobbyColors.BannerDefault,
                    )
                    BannerShadowedText(
                        text = member.username,
                        style = MaterialTheme.typography.titleMedium,
                        color = LobbyColors.Foreground,
                        modifier = Modifier.weight(1f),
                    )
                    if (member.isOwner) {
                        Surface(
                            color = Color.Black.copy(alpha = 0.45f),
                            shape = RoundedCornerShape(6.dp),
                        ) {
                            Text(
                                text = "Owner",
                                style = MaterialTheme.typography.labelSmall,
                                color = LobbyColors.Foreground,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                            )
                        }
                    }
                }
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .border(1.dp, Color.White.copy(alpha = 0.14f), shape),
                )
            }

            val presenceText = when (member.presence) {
                MobilePresence.ONLINE -> if (member.inVoice) "In Voice" else "Online"
                MobilePresence.IDLE -> "Idle"
                MobilePresence.DND -> "Do Not Disturb"
                MobilePresence.OFFLINE -> "Offline"
            }
            Text(
                text = presenceText,
                style = MaterialTheme.typography.bodySmall,
                color = LobbyColors.MutedForeground,
            )

            if (!isMe && voiceEnabled) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "Voice volume",
                            style = MaterialTheme.typography.bodyMedium,
                            color = LobbyColors.Foreground,
                        )
                        Text(
                            text = "$sliderVolume%",
                            style = MaterialTheme.typography.labelMedium,
                            color = if (sliderVolume == 100) LobbyColors.MutedForeground else LobbyColors.Accent,
                            modifier = Modifier.clickable {
                                haptics(HapticKind.TICK)
                                sliderVolume = 100
                                onSetVolume(100)
                            },
                        )
                    }
                    Slider(
                        value = sliderVolume.toFloat(),
                        onValueChange = { sliderVolume = it.roundToInt() },
                        onValueChangeFinished = { onSetVolume(sliderVolume) },
                        valueRange = 0f..200f,
                        colors = SliderDefaults.colors(
                            thumbColor = LobbyColors.Accent,
                            activeTrackColor = LobbyColors.Primary,
                            inactiveTrackColor = LobbyColors.Elevated,
                        ),
                    )
                }
            }

            if (meIsOwner && !isMe) {
                HorizontalDivider(color = LobbyColors.Border)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    CompactActionButton(
                        label = "Make owner",
                        enabled = !ownerActing,
                        onClick = {
                            haptics(HapticKind.TICK)
                            confirmMakeOwner = true
                        },
                        modifier = Modifier.weight(1f),
                    )
                    CompactActionButton(
                        label = "Remove Member",
                        danger = true,
                        enabled = !ownerActing,
                        onClick = {
                            haptics(HapticKind.TICK)
                            confirmRemove = true
                        },
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }

    if (confirmMakeOwner) {
        AlertDialog(
            onDismissRequest = { confirmMakeOwner = false },
            containerColor = LobbyColors.Popover,
            titleContentColor = LobbyColors.Foreground,
            textContentColor = LobbyColors.ChromeSecondary,
            shape = RoundedCornerShape(LobbyRadius.Overlay),
            title = { Text("Make ${member.username} owner?", style = MaterialTheme.typography.titleMedium) },
            text = {
                Text(
                    "You will hand over Lobby ownership to ${member.username}.",
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmMakeOwner = false
                        onDismiss()
                        haptics(HapticKind.CONFIRM)
                        onMakeOwner()
                    },
                ) {
                    Text("Make owner", color = LobbyColors.Accent)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmMakeOwner = false }) {
                    Text("Cancel", color = LobbyColors.ChromeSecondary)
                }
            },
        )
    }

    if (confirmRemove) {
        AlertDialog(
            onDismissRequest = { confirmRemove = false },
            containerColor = LobbyColors.Popover,
            titleContentColor = LobbyColors.Foreground,
            textContentColor = LobbyColors.ChromeSecondary,
            shape = RoundedCornerShape(LobbyRadius.Overlay),
            title = { Text("Remove ${member.username}?", style = MaterialTheme.typography.titleMedium) },
            text = {
                Text(
                    "${member.username} will be signed out of this Lobby immediately.",
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmRemove = false
                        onDismiss()
                        haptics(HapticKind.CONFIRM)
                        onRemoveMember()
                    },
                ) {
                    Text("Remove", color = LobbyColors.Danger)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmRemove = false }) {
                    Text("Cancel", color = LobbyColors.ChromeSecondary)
                }
            },
        )
    }
}

@Composable
private fun SettingsEyebrow(label: String) {
    Text(
        text = label,
        style = MaterialTheme.typography.labelSmall,
        color = LobbyColors.MutedForeground,
        letterSpacing = 0.7.sp,
        modifier = Modifier.padding(horizontal = 2.dp, vertical = 2.dp),
    )
}

@Composable
private fun SettingsSwitchRow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    label: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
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
            modifier = Modifier.weight(1f),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = if (checked) LobbyColors.Accent else LobbyColors.MutedForeground,
                modifier = Modifier.size(18.dp),
            )
            Text(
                text = label,
                style = MaterialTheme.typography.bodyMedium,
                color = LobbyColors.Foreground,
            )
        }
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            colors = SwitchDefaults.colors(
                checkedThumbColor = LobbyColors.Foreground,
                checkedTrackColor = LobbyColors.Primary,
                uncheckedThumbColor = LobbyColors.Foreground,
                uncheckedTrackColor = LobbyColors.ElevatedActive,
                uncheckedBorderColor = Color.Transparent,
            ),
        )
    }
}

@Composable
private fun CompactActionButton(
    label: String,
    danger: Boolean = false,
    enabled: Boolean = true,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val shape = RoundedCornerShape(LobbyRadius.Control)
    Surface(
        color = if (danger) LobbyColors.DangerSurface.copy(alpha = 0.55f) else LobbyColors.Elevated,
        shape = shape,
        border = BorderStroke(
            1.dp,
            if (danger) LobbyColors.Danger.copy(alpha = 0.35f) else LobbyColors.Border,
        ),
        modifier = modifier
            .height(40.dp)
            .clip(shape)
            .clickable(enabled = enabled, onClick = onClick),
    ) {
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier.padding(horizontal = 12.dp),
        ) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
                color = if (danger) LobbyColors.DangerText else LobbyColors.Foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
