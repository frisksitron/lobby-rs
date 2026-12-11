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
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import io.github.frisksitron.lobby.mobile.AudioRouteKind
import io.github.frisksitron.lobby.mobile.AudioRouteOption
import io.github.frisksitron.lobby.mobile.HapticKind
import io.github.frisksitron.lobby.mobile.model.rememberBannerBitmap
import io.github.frisksitron.lobby.mobile.rememberHaptics
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import uniffi.lobby_ffi.MobileMember
import uniffi.lobby_ffi.MobilePhase
import uniffi.lobby_ffi.MobilePresence
import uniffi.lobby_ffi.MobileSessionSnapshot
import uniffi.lobby_ffi.MobileVoicePhase

/**
 * Desktop-faithful Voice card (`voice_bar.rs` + `voice_controls.rs`):
 * - While idle, the top row is always a full-width tappable "Join Voice" row with desktop's dashed
 *   phone ring, even when other Members are already in Voice underneath.
 * - While in Voice, the top row swaps in-place to desktop's layout: a "Leave" pill on the left and
 *   a grouped icon-only Mute / Deafen / Audio-route pill on the right, with Member rows below.
 */
@Composable
internal fun VoiceSection(
    snapshot: MobileSessionSnapshot,
    speakerphoneOn: Boolean,
    audioRouteLabel: String,
    availableAudioRoutes: List<AudioRouteOption>,
    onJoinVoice: () -> Unit,
    onLeaveVoice: () -> Unit,
    onToggleMute: () -> Unit,
    onToggleDeafen: () -> Unit,
    onToggleSpeakerphone: () -> Unit,
    onOpenAudioRoutes: () -> Unit,
) {
    val haptics = rememberHaptics()
    val voice = snapshot.voice
    val inVoiceMembers = remember(snapshot.members) { snapshot.members.filter { it.inVoice } }
    var displayedVoiceMembers by remember(snapshot.origin) { mutableStateOf(inVoiceMembers) }
    if (inVoiceMembers.isNotEmpty()) {
        displayedVoiceMembers = inVoiceMembers
    }
    val active = voice.phase != MobileVoicePhase.IDLE
    val occupied = active || inVoiceMembers.isNotEmpty()
    val canJoin = snapshot.phase == MobilePhase.CONNECTED
    val expandSpring = remember {
        spring<IntSize>(
            dampingRatio = Spring.DampingRatioNoBouncy,
            stiffness = Spring.StiffnessMediumLow,
        )
    }

    val cardBg by animateColorAsState(
        targetValue = if (occupied) LobbyColors.VoiceCard else LobbyColors.Muted,
        animationSpec = tween(220),
        label = "voiceCardBg",
    )
    val cardBorder by animateColorAsState(
        targetValue = when {
            voice.phase == MobileVoicePhase.RECONNECTING -> LobbyColors.Warning.copy(alpha = 0.55f)
            active -> LobbyColors.VoiceCardBorder
            else -> LobbyColors.Border
        },
        animationSpec = tween(220),
        label = "voiceCardBorder",
    )

    val shape = RoundedCornerShape(LobbyRadius.Page)

    Surface(
        color = cardBg,
        shape = shape,
        border = BorderStroke(1.dp, cardBorder),
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 6.dp, end = 6.dp, bottom = 6.dp)
            .clip(shape),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            AnimatedContent(
                targetState = active,
                transitionSpec = {
                    (fadeIn(tween(180)) togetherWith fadeOut(tween(120)))
                        .using(SizeTransform(clip = false))
                },
                label = "voiceTopRow",
            ) { inVoice ->
                if (!inVoice) {
                    val joinInk = when {
                        !canJoin -> LobbyColors.MutedForeground
                        occupied -> LobbyColors.Foreground
                        else -> LobbyColors.ChromeSecondary
                    }
                    val ringColor = if (canJoin) {
                        LobbyColors.VoiceJoinRing
                    } else {
                        LobbyColors.MutedForeground.copy(alpha = 0.4f)
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable(
                                interactionSource = remember { MutableInteractionSource() },
                                indication = ripple(color = LobbyColors.Accent),
                                enabled = canJoin,
                            ) {
                                haptics(HapticKind.CONFIRM)
                                onJoinVoice()
                            }
                            .padding(horizontal = 12.dp, vertical = 6.dp)
                            .height(40.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                            modifier = Modifier.weight(1f),
                        ) {
                            Box(
                                modifier = Modifier.size(28.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Canvas(modifier = Modifier.fillMaxSize()) {
                                    drawCircle(
                                        color = ringColor,
                                        style = Stroke(
                                            width = 1.2.dp.toPx(),
                                            pathEffect = PathEffect.dashPathEffect(
                                                floatArrayOf(6f, 5f),
                                                0f,
                                            ),
                                        ),
                                    )
                                }
                                Icon(
                                    imageVector = LobbyIcons.Phone,
                                    contentDescription = null,
                                    tint = if (occupied && canJoin) LobbyColors.Foreground else joinInk,
                                    modifier = Modifier.size(14.dp),
                                )
                            }
                            Text(
                                text = "Join Voice",
                                style = MaterialTheme.typography.titleSmall,
                                color = joinInk,
                                maxLines = 1,
                            )
                        }
                        Text(
                            text = if (canJoin) "Tap to join" else "Offline",
                            style = MaterialTheme.typography.labelSmall,
                            color = if (occupied) LobbyColors.ChromeSecondary.copy(alpha = 0.72f) else LobbyColors.MutedForeground,
                        )
                    }
                } else {
                    val bluetoothActive = availableAudioRoutes.any {
                        it.active && it.kind == AudioRouteKind.BLUETOOTH
                    }
                    val routeIcon = when {
                        bluetoothActive -> LobbyIcons.Bluetooth
                        speakerphoneOn -> LobbyIcons.Volume2
                        else -> LobbyIcons.VolumeLow
                    }
                    val routeHighlighted = bluetoothActive || speakerphoneOn
                    val voiceReady = voice.phase != MobileVoicePhase.JOINING

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 10.dp, vertical = 6.dp)
                            .height(40.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Surface(
                            color = LobbyColors.VoiceControlWell,
                            shape = CircleShape,
                            modifier = Modifier
                                .height(40.dp)
                                .clip(CircleShape)
                                .clickable(
                                    interactionSource = remember { MutableInteractionSource() },
                                    indication = ripple(color = LobbyColors.Danger),
                                ) {
                                    haptics(HapticKind.CONFIRM)
                                    onLeaveVoice()
                                },
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(7.dp),
                            ) {
                                Icon(
                                    imageVector = LobbyIcons.PhoneOff,
                                    contentDescription = "Leave Voice",
                                    tint = LobbyColors.Foreground,
                                    modifier = Modifier.size(17.dp),
                                )
                                Text(
                                    text = "Leave",
                                    style = MaterialTheme.typography.labelLarge,
                                    color = LobbyColors.Foreground,
                                    maxLines = 1,
                                )
                            }
                        }

                        if (voice.phase == MobileVoicePhase.RECONNECTING) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(16.dp),
                                strokeWidth = 2.dp,
                                color = LobbyColors.Warning,
                            )
                        }

                        Surface(
                            color = LobbyColors.VoiceControlWell,
                            shape = CircleShape,
                            modifier = Modifier.height(40.dp),
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                VoiceControlIconButton(
                                    icon = if (voice.muted) LobbyIcons.MicOff else LobbyIcons.Mic,
                                    contentDescription = if (voice.muted) "Unmute" else "Mute",
                                    enabled = voiceReady,
                                    containerColor = if (voice.muted) LobbyColors.DangerSurface else Color.Transparent,
                                    contentColor = if (voice.muted) LobbyColors.DangerText else LobbyColors.Foreground,
                                    onClick = {
                                        haptics(HapticKind.TOGGLE)
                                        onToggleMute()
                                    },
                                )
                                VoiceControlIconButton(
                                    icon = if (voice.deafened) LobbyIcons.HeadphoneOff else LobbyIcons.Headphones,
                                    contentDescription = if (voice.deafened) "Undeafen" else "Deafen",
                                    enabled = voiceReady,
                                    containerColor = if (voice.deafened) LobbyColors.DangerSurface else Color.Transparent,
                                    contentColor = if (voice.deafened) LobbyColors.DangerText else LobbyColors.Foreground,
                                    onClick = {
                                        haptics(HapticKind.TOGGLE)
                                        onToggleDeafen()
                                    },
                                )
                                VoiceControlIconButton(
                                    icon = routeIcon,
                                    contentDescription = audioRouteLabel,
                                    enabled = true,
                                    containerColor = if (routeHighlighted) LobbyColors.VoiceControlActive else Color.Transparent,
                                    contentColor = LobbyColors.Foreground,
                                    onClick = {
                                        haptics(HapticKind.TICK)
                                        if (availableAudioRoutes.size > 2) {
                                            onOpenAudioRoutes()
                                        } else {
                                            onToggleSpeakerphone()
                                        }
                                    },
                                )
                            }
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
                        .padding(start = 8.dp, end = 8.dp, top = 2.dp, bottom = 8.dp)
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
                                localInVoice = active,
                                connecting = member.id == snapshot.meId && voice.phase == MobileVoicePhase.JOINING,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun VoiceControlIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    containerColor: Color,
    contentColor: Color,
    enabled: Boolean = true,
) {
    val effectiveTint = if (enabled) contentColor else contentColor.copy(alpha = 0.42f)
    Box(
        modifier = Modifier
            .size(40.dp)
            .clip(CircleShape)
            .background(if (enabled) containerColor else Color.Transparent)
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = ripple(color = LobbyColors.Accent),
                enabled = enabled,
                onClick = onClick,
            ),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = contentDescription,
            tint = effectiveTint,
            modifier = Modifier.size(18.dp),
        )
    }
}

/**
 * Desktop-faithful `MemberRow` (`crates/lobby-desktop/src/components/member_row.rs`):
 * rounded card backed by the Member's full-bleed `right_fade_banner`, with presence/speaking dot
 * on the left, live Screen Share badge, crisp speaking or banner rim, and Voice status icons.
 */
@Composable
internal fun MemberBannerRow(
    origin: String,
    member: MobileMember,
    isMe: Boolean,
    inVoiceGroup: Boolean,
    localInVoice: Boolean = false,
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
    val rowHeight = when {
        banner != null && !inVoiceGroup -> 70.dp
        banner != null -> 60.dp
        inVoiceGroup -> 44.dp
        else -> 42.dp
    }
    val surfaceColor = if (inVoiceGroup) LobbyColors.VoiceCard else LobbyColors.Sheet
    val baseFill = if (inVoiceGroup) LobbyColors.VoiceControlWell else Color.Transparent

    val rimColor by animateColorAsState(
        targetValue = when {
            speaking -> LobbyColors.Success.copy(alpha = 0.90f)
            connecting -> LobbyColors.Accent.copy(alpha = 0.45f)
            banner != null -> Color.White.copy(alpha = 0.10f)
            else -> Color.Transparent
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
                .padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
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
                PresenceDot(
                    presence = member.presence,
                    size = 9.dp,
                    cutout = LobbyColors.Sheet,
                )
            }

            Text(
                text = member.username,
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = if (banner != null || speaking) FontWeight.SemiBold else FontWeight.Medium,
                color = if (offline && !inVoiceGroup) LobbyColors.MutedForeground else LobbyColors.Foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )

            if (member.sharingScreen) {
                Surface(
                    color = LobbyColors.LiveRed.copy(alpha = 0.20f),
                    shape = RoundedCornerShape(6.dp),
                    border = BorderStroke(1.dp, LobbyColors.LiveRed.copy(alpha = 0.50f)),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 7.dp, vertical = 3.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Icon(
                            imageVector = LobbyIcons.Monitor,
                            contentDescription = "Screen Share",
                            tint = LobbyColors.LiveRed,
                            modifier = Modifier.size(12.dp),
                        )
                        Text(
                            text = "LIVE",
                            style = MaterialTheme.typography.labelSmall,
                            color = LobbyColors.LiveRed,
                        )
                    }
                }
            }

            if (member.inVoice) {
                if (inVoiceGroup) {
                    val showVoiceMarks = !(isMe && localInVoice) && (member.deafened || member.muted)
                    if (showVoiceMarks) {
                        val marksModifier = if (banner != null) {
                            Modifier
                                .clip(CircleShape)
                                .background(LobbyColors.VoiceControlWell)
                                .padding(horizontal = 7.dp, vertical = 5.dp)
                        } else {
                            Modifier
                        }
                        Row(
                            modifier = marksModifier,
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            if (member.deafened) {
                                Icon(
                                    imageVector = LobbyIcons.HeadphoneOff,
                                    contentDescription = "Deafened",
                                    tint = LobbyColors.Danger,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                            if (member.muted) {
                                Icon(
                                    imageVector = LobbyIcons.MicOff,
                                    contentDescription = "Muted",
                                    tint = LobbyColors.Danger,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                        }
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
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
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
