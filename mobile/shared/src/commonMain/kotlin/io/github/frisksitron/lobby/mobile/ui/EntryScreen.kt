package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.frisksitron.lobby.mobile.HapticKind
import io.github.frisksitron.lobby.mobile.PlatformBackHandler
import io.github.frisksitron.lobby.mobile.model.rememberBannerBitmap
import io.github.frisksitron.lobby.mobile.readClipboardText
import io.github.frisksitron.lobby.mobile.rememberHaptics
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import kotlinx.coroutines.delay
import uniffi.lobby_ffi.MobileEntryStep
import uniffi.lobby_ffi.MobileEntryView
import uniffi.lobby_ffi.MobileResend
import uniffi.lobby_ffi.MobileSaidKind
import kotlin.math.PI
import kotlin.math.roundToInt
import kotlin.math.sin

const val MAGIC_CODE_LEN = 8

/**
 * Exact Kotlin port of desktop `code_input::code_from`: extracts an 8-digit Magic Code from
 * pasted text or an email body, ignoring spaces or dashes separating digits.
 */
fun extractMagicCode(text: String): String? {
    val squeezed = text.filter { !it.isWhitespace() && it != '-' }
    if (squeezed.length == MAGIC_CODE_LEN && squeezed.all { it in '0'..'9' }) {
        return squeezed
    }
    val chars = text.toCharArray()
    val digits = StringBuilder()
    var i = 0
    while (i <= chars.size) {
        val c = chars.getOrNull(i)
        when {
            c != null && c in '0'..'9' -> digits.append(c)
            (c == ' ' || c == '-') &&
                digits.isNotEmpty() &&
                chars.getOrNull(i - 1)?.let { it in '0'..'9' } == true &&
                chars.getOrNull(i + 1)?.let { it in '0'..'9' } == true -> {
                // Single separator inside a digit group keeps the run going.
            }
            else -> {
                if (digits.length == MAGIC_CODE_LEN) return digits.toString()
                digits.clear()
            }
        }
        i++
    }
    return null
}

@Composable
fun EntryScreen(
    view: MobileEntryView,
    onCancel: () -> Unit,
    onConnectAddress: (String) -> Unit,
    onEdited: () -> Unit,
    onSendCode: (String) -> Unit,
    onResend: () -> Unit,
    onSubmitCode: (String) -> Unit,
    onPickName: (String) -> Unit,
    onCheckNow: () -> Unit,
    onBack: () -> Unit,
) {
    val haptics = rememberHaptics()
    var address by remember { mutableStateOf(view.origin.orEmpty()) }
    var email by remember { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    var username by remember { mutableStateOf("") }
    var wrongFlashActive by remember { mutableStateOf(false) }
    var lastWrongCount by remember { mutableLongStateOf(view.wrongCodes.toLong()) }
    val shakeAnim = remember { Animatable(0f) }

    LaunchedEffect(view.origin) {
        val origin = view.origin
        if (address.isBlank() && !origin.isNullOrBlank()) {
            address = origin
        }
    }

    LaunchedEffect(view.epoch) {
        view.fillEmail?.let { email = it }
        view.fillUsername?.let { username = it }
        if (view.step is MobileEntryStep.Code) {
            code = ""
        }
    }

    LaunchedEffect(view.wrongCodes) {
        val current = view.wrongCodes.toLong()
        if (current > lastWrongCount) {
            lastWrongCount = current
            wrongFlashActive = true
            haptics(HapticKind.REJECT)
            shakeAnim.snapTo(0f)
            shakeAnim.animateTo(1f, animationSpec = tween(durationMillis = 260))
            delay(180)
            code = ""
            wrongFlashActive = false
        } else {
            lastWrongCount = current
        }
    }

    PlatformBackHandler {
        if (view.step is MobileEntryStep.Address) onCancel() else onBack()
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(LobbyColors.Sheet)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
    ) {
        // Chrome bar matching desktop title bar
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            LobbyIconButton(
                icon = LobbyIcons.ChevronLeft,
                contentDescription = "Back",
                onClick = {
                    haptics(HapticKind.TICK)
                    if (view.step is MobileEntryStep.Address) onCancel() else onBack()
                },
                size = 46.dp,
                iconSize = 24.dp,
            )
            val lobbyName = view.lobbyName
            val origin = view.origin
            if (lobbyName != null && origin != null) {
                val banner = rememberBannerBitmap(origin, view.lobbyIconBlobId)
                if (banner != null) {
                    val shape = RoundedCornerShape(LobbyRadius.Control)
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .height(46.dp)
                            .clip(shape)
                            .background(LobbyColors.Sheet),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        RightFadeBannerBackdrop(
                            bitmap = banner,
                            surface = LobbyColors.Sheet,
                            cornerRadius = LobbyRadius.Control,
                            modifier = Modifier.fillMaxSize(),
                        )
                        Text(
                            text = lobbyName,
                            style = MaterialTheme.typography.titleMedium,
                            color = LobbyColors.Foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 14.dp),
                        )
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .border(1.dp, Color.White.copy(alpha = 0.12f), shape),
                        )
                    }
                } else {
                    Text(
                        text = lobbyName,
                        style = MaterialTheme.typography.titleMedium,
                        color = LobbyColors.Foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier
                            .weight(1f)
                            .padding(horizontal = 4.dp),
                    )
                }
            } else {
                Text(
                    text = "Add Lobby",
                    style = MaterialTheme.typography.titleMedium,
                    color = LobbyColors.Foreground,
                )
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
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 22.dp, vertical = 24.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                StepRail(
                    view = view,
                    onStepBack = {
                        haptics(HapticKind.TICK)
                        onBack()
                    },
                )
                Spacer(Modifier.height(6.dp))

                AnimatedContent(
                    targetState = view.step::class,
                    transitionSpec = {
                        (fadeIn(tween(220)) + slideInVertically(tween(220)) { it / 16 }) togetherWith
                            (fadeOut(tween(140)) + slideOutVertically(tween(140)) { -it / 24 })
                    },
                    label = "entryStep",
                ) { _ ->
                    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                        when (val step = view.step) {
                            is MobileEntryStep.Address -> {
                                QuestionHeader(
                                    title = "Which Lobby?",
                                    subtitle = "Enter the address of your friend group's Lobby.",
                                )
                                LobbyTextField(
                                    value = address,
                                    onValueChange = {
                                        address = it
                                        onEdited()
                                    },
                                    placeholder = "lobby.example.com",
                                    enabled = !view.busy,
                                    isError = view.said?.kind == MobileSaidKind.ERROR,
                                    keyboardOptions = KeyboardOptions(
                                        keyboardType = KeyboardType.Uri,
                                        imeAction = ImeAction.Go,
                                    ),
                                    keyboardActions = KeyboardActions(
                                        onGo = {
                                            if (address.isNotBlank() && !view.busy && !view.held) {
                                                haptics(HapticKind.CONFIRM)
                                                onConnectAddress(address)
                                            }
                                        },
                                    ),
                                )
                                LobbyPrimaryButton(
                                    label = if (view.busy) "Connecting…" else "Continue",
                                    busy = view.busy,
                                    enabled = address.isNotBlank() && !view.held,
                                    onClick = {
                                        haptics(HapticKind.CONFIRM)
                                        onConnectAddress(address)
                                    },
                                )
                            }

                            is MobileEntryStep.Email -> {
                                QuestionHeader(
                                    title = "What's your email?",
                                    subtitle = "We'll send an 8-digit Magic Code to sign you in.",
                                )
                                LobbyTextField(
                                    value = email,
                                    onValueChange = {
                                        email = it
                                        onEdited()
                                    },
                                    placeholder = "you@example.com",
                                    enabled = !view.busy,
                                    isError = view.said?.kind == MobileSaidKind.ERROR,
                                    keyboardOptions = KeyboardOptions(
                                        keyboardType = KeyboardType.Email,
                                        imeAction = ImeAction.Go,
                                    ),
                                    keyboardActions = KeyboardActions(
                                        onGo = {
                                            if (email.isNotBlank() && !view.busy && !view.held) {
                                                haptics(HapticKind.CONFIRM)
                                                onSendCode(email)
                                            }
                                        },
                                    ),
                                )
                                LobbyPrimaryButton(
                                    label = if (view.busy) "Sending…" else "Send Magic Code",
                                    busy = view.busy,
                                    enabled = email.isNotBlank() && !view.held,
                                    onClick = {
                                        haptics(HapticKind.CONFIRM)
                                        onSendCode(email)
                                    },
                                )
                            }

                            is MobileEntryStep.Code -> {
                                val clipboardCode = remember(view.epoch, code) {
                                    readClipboardText()?.let(::extractMagicCode)
                                }
                                QuestionHeader(
                                    title = "Enter your Magic Code",
                                    subtitle = buildString {
                                        append("Sent to ${step.email}")
                                        view.codeLabel?.let { append(" · #$it") }
                                    },
                                )
                                val shakeOffsetPx = if (wrongFlashActive) {
                                    val t = shakeAnim.value
                                    val sway = sin(t * 2.0 * PI) * (1.0 - t) * (1.0 - t) * 26.0
                                    sway.roundToInt()
                                } else {
                                    0
                                }
                                MagicCodeOtpField(
                                    value = code,
                                    enabled = !view.busy && !view.held,
                                    wrong = wrongFlashActive,
                                    onValueChange = { raw ->
                                        val extracted = if (raw.length > 1) {
                                            extractMagicCode(raw)
                                        } else {
                                            null
                                        }
                                        val next = extracted ?: raw.filter { it in '0'..'9' }.take(MAGIC_CODE_LEN)
                                        if (next != code) {
                                            code = next
                                            onEdited()
                                            haptics(HapticKind.TICK)
                                            if (next.length == MAGIC_CODE_LEN && !view.busy && !view.held) {
                                                haptics(HapticKind.CONFIRM)
                                                onSubmitCode(next)
                                            }
                                        }
                                    },
                                    modifier = Modifier.offset { IntOffset(shakeOffsetPx, 0) },
                                )
                                if (clipboardCode != null && code.isEmpty() && !view.busy) {
                                    Surface(
                                        color = LobbyColors.AccentSubtle,
                                        shape = RoundedCornerShape(LobbyRadius.Control),
                                        border = BorderStroke(1.dp, LobbyColors.Accent.copy(alpha = 0.35f)),
                                        modifier = Modifier
                                            .clip(RoundedCornerShape(LobbyRadius.Control))
                                            .clickable {
                                                haptics(HapticKind.CONFIRM)
                                                code = clipboardCode
                                                onEdited()
                                                onSubmitCode(clipboardCode)
                                            },
                                    ) {
                                        Row(
                                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        ) {
                                            Icon(
                                                imageVector = LobbyIcons.Paste,
                                                contentDescription = null,
                                                tint = LobbyColors.Accent,
                                                modifier = Modifier.size(16.dp),
                                            )
                                            Text(
                                                text = "Paste ${clipboardCode.substring(0, 4)} ${clipboardCode.substring(4)}",
                                                style = MaterialTheme.typography.labelMedium,
                                                color = LobbyColors.Foreground,
                                            )
                                        }
                                    }
                                }
                                if (view.busy) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                    ) {
                                        CircularProgressIndicator(
                                            modifier = Modifier.size(16.dp),
                                            strokeWidth = 2.dp,
                                            color = LobbyColors.Accent,
                                        )
                                        Text(
                                            text = "Checking code…",
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = LobbyColors.MutedForeground,
                                        )
                                    }
                                }
                                LobbySecondaryButton(
                                    label = when (view.resend) {
                                        MobileResend.READY -> "Send a new code"
                                        MobileResend.WAIT -> "Wait a moment to resend…"
                                        MobileResend.CAPPED -> "Code limit reached"
                                    },
                                    enabled = !view.busy && view.resend == MobileResend.READY,
                                    onClick = {
                                        haptics(HapticKind.TICK)
                                        onResend()
                                    },
                                )
                            }

                            is MobileEntryStep.Name -> {
                                QuestionHeader(
                                    title = if (step.isCreateLobby) "Create this Lobby" else "Pick your Member name",
                                    subtitle = if (step.isCreateLobby) {
                                        "You'll be the owner of this Lobby."
                                    } else {
                                        "Members will see this name when they Vouch for you."
                                    },
                                )
                                LobbyTextField(
                                    value = username,
                                    onValueChange = {
                                        username = it
                                        onEdited()
                                    },
                                    placeholder = "Your name",
                                    enabled = !view.busy,
                                    isError = view.said?.kind == MobileSaidKind.ERROR,
                                    keyboardOptions = KeyboardOptions(
                                        capitalization = KeyboardCapitalization.Words,
                                        imeAction = ImeAction.Done,
                                    ),
                                    keyboardActions = KeyboardActions(
                                        onDone = {
                                            if (username.isNotBlank() && !view.busy && !view.held) {
                                                haptics(HapticKind.CONFIRM)
                                                onPickName(username)
                                            }
                                        },
                                    ),
                                )
                                LobbyPrimaryButton(
                                    label = when {
                                        view.busy -> "Setting up…"
                                        step.isCreateLobby -> "Set Up Lobby"
                                        else -> "Ask to Join"
                                    },
                                    busy = view.busy,
                                    enabled = username.isNotBlank() && !view.held,
                                    onClick = {
                                        haptics(HapticKind.CONFIRM)
                                        onPickName(username)
                                    },
                                )
                            }

                            is MobileEntryStep.AwaitingVouch -> {
                                PulsingWaitingMark()
                                QuestionHeader(
                                    title = "Waiting for a Vouch",
                                    subtitle = "Any Member of ${view.lobbyName ?: "this Lobby"} can let you in. " +
                                        "We check automatically every few seconds.",
                                )
                                LobbyPrimaryButton(
                                    label = if (view.busy) "Checking…" else "Check now",
                                    busy = view.busy,
                                    enabled = true,
                                    onClick = {
                                        haptics(HapticKind.TICK)
                                        onCheckNow()
                                    },
                                )
                            }

                            is MobileEntryStep.Closed -> {
                                LobbyIconDisc(
                                    icon = LobbyIcons.AlertCircle,
                                    size = 52.dp,
                                    accent = LobbyColors.Danger,
                                )
                                QuestionHeader(
                                    title = "Cannot join right now",
                                    subtitle = step.reason,
                                )
                                LobbySecondaryButton(
                                    label = "Back to Lobbies",
                                    enabled = true,
                                    onClick = onCancel,
                                )
                            }

                            is MobileEntryStep.SignedIn -> {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    CircularProgressIndicator(
                                        modifier = Modifier.size(18.dp),
                                        strokeWidth = 2.dp,
                                        color = LobbyColors.Accent,
                                    )
                                    Text(
                                        text = "Signed in — connecting…",
                                        style = MaterialTheme.typography.bodyLarge,
                                        color = LobbyColors.Foreground,
                                    )
                                }
                            }
                        }
                    }
                }

                // Reserved feedback slot (desktop `auth.rs` rule: feedback never shifts layout)
                Box(modifier = Modifier.height(48.dp)) {
                    view.said?.let { said ->
                        val (icon, color) = when (said.kind) {
                            MobileSaidKind.ERROR -> LobbyIcons.AlertCircle to LobbyColors.Danger
                            MobileSaidKind.NOTICE -> LobbyIcons.CheckCircle to LobbyColors.Success
                            MobileSaidKind.INFO -> LobbyIcons.Info to LobbyColors.Accent
                            MobileSaidKind.HINT -> null to LobbyColors.MutedForeground
                        }
                        Row(
                            verticalAlignment = Alignment.Top,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            if (icon != null) {
                                Icon(
                                    imageVector = icon,
                                    contentDescription = null,
                                    tint = color,
                                    modifier = Modifier.padding(top = 2.dp).size(16.dp),
                                )
                            }
                            Text(
                                text = said.message,
                                style = MaterialTheme.typography.bodySmall,
                                color = color,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        }
    }
}

/**
 * Desktop's 8-cell Magic Code input (`components/code_input.rs`): two groups of four cells with
 * a crisp lavender focus ring, blinking caret, smart paste, and instant submit on the 8th digit.
 */
@Suppress("DEPRECATION")
@Composable
private fun MagicCodeOtpField(
    value: String,
    enabled: Boolean,
    wrong: Boolean,
    onValueChange: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val focusRequester = remember { FocusRequester() }
    var focused by remember { mutableStateOf(false) }

    LaunchedEffect(Unit) {
        runCatching { focusRequester.requestFocus() }
    }

    val blinkTransition = rememberInfiniteTransition(label = "otpCaret")
    val caretAlpha by blinkTransition.animateFloat(
        initialValue = 1f,
        targetValue = 0f,
        animationSpec = infiniteRepeatable(
            animation = tween(550),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "otpCaretAlpha",
    )

    Box(modifier = modifier.fillMaxWidth()) {
        // Hidden backing field captures IME digits, backspace, and clipboard paste seamlessly.
        BasicTextField(
            value = value,
            onValueChange = onValueChange,
            enabled = enabled,
            singleLine = true,
            cursorBrush = SolidColor(Color.Transparent),
            keyboardOptions = KeyboardOptions(
                keyboardType = KeyboardType.Number,
                imeAction = ImeAction.Done,
                autoCorrectEnabled = false,
            ),
            modifier = Modifier
                .size(1.dp)
                .alpha(0.01f)
                .focusRequester(focusRequester)
                .onFocusChanged { focused = it.isFocused },
        )

        val cursor = value.length.coerceAtMost(MAGIC_CODE_LEN - 1)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(
                    interactionSource = remember { MutableInteractionSource() },
                    indication = null,
                    enabled = enabled,
                ) {
                    runCatching { focusRequester.requestFocus() }
                },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            for (i in 0 until MAGIC_CODE_LEN) {
                if (i == 4) {
                    Spacer(Modifier.width(8.dp))
                }
                val ch = value.getOrNull(i)
                val isHere = focused && enabled && i == cursor && !wrong
                val borderColor by animateColorAsState(
                    targetValue = when {
                        wrong -> LobbyColors.Danger
                        isHere -> LobbyColors.Accent
                        ch != null -> LobbyColors.InputBorder
                        else -> LobbyColors.ComposerBorder
                    },
                    animationSpec = tween(140),
                    label = "otpCellBorder$i",
                )
                val bgColor = if (enabled) LobbyColors.Composer else LobbyColors.Muted

                Box(
                    modifier = Modifier
                        .weight(1f)
                        .height(52.dp)
                        .clip(RoundedCornerShape(LobbyRadius.Control))
                        .background(bgColor)
                        .border(
                            width = if (isHere || wrong) 1.5.dp else 1.dp,
                            color = borderColor,
                            shape = RoundedCornerShape(LobbyRadius.Control),
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    if (ch != null) {
                        Text(
                            text = ch.toString(),
                            fontSize = 20.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = if (wrong) LobbyColors.Danger else LobbyColors.Foreground,
                        )
                    } else if (isHere) {
                        Box(
                            modifier = Modifier
                                .width(2.dp)
                                .height(22.dp)
                                .alpha(caretAlpha)
                                .background(LobbyColors.Accent),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun PulsingWaitingMark() {
    val pulse = rememberInfiniteTransition(label = "vouchPulse")
    val ringScale by pulse.animateFloat(
        initialValue = 1.0f,
        targetValue = 1.32f,
        animationSpec = infiniteRepeatable(
            animation = tween(1100),
            repeatMode = RepeatMode.Restart,
        ),
        label = "vouchRingScale",
    )
    val ringAlpha by pulse.animateFloat(
        initialValue = 0.55f,
        targetValue = 0f,
        animationSpec = infiniteRepeatable(
            animation = tween(1100),
            repeatMode = RepeatMode.Restart,
        ),
        label = "vouchRingAlpha",
    )

    Box(modifier = Modifier.size(56.dp), contentAlignment = Alignment.Center) {
        Box(
            modifier = Modifier
                .size(48.dp)
                .scale(ringScale)
                .alpha(ringAlpha)
                .clip(CircleShape)
                .border(2.dp, LobbyColors.Accent, CircleShape),
        )
        LobbyIconDisc(
            icon = LobbyIcons.Users,
            size = 48.dp,
            accent = LobbyColors.Accent,
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun StepRail(
    view: MobileEntryView,
    onStepBack: () -> Unit,
) {
    val activeIdx = when (view.step) {
        is MobileEntryStep.Address -> 0
        is MobileEntryStep.Email -> 1
        is MobileEntryStep.Code -> 2
        is MobileEntryStep.Name, is MobileEntryStep.AwaitingVouch,
        is MobileEntryStep.Closed, is MobileEntryStep.SignedIn,
        -> 3
    }
    val labels = if (activeIdx >= 3) {
        listOf("Lobby", "Email", "Code", "Name")
    } else {
        listOf("Lobby", "Email", "Code")
    }
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        labels.forEachIndexed { idx, label ->
            val current = idx == activeIdx
            val done = idx < activeIdx
            val canStepBack = done && idx == activeIdx - 1 && !view.busy
            val chipLabel = when {
                idx == 0 && done && !view.lobbyName.isNullOrBlank() -> view.lobbyName!!
                else -> label
            }
            val shape = RoundedCornerShape(LobbyRadius.Control)
            Surface(
                color = when {
                    current -> LobbyColors.AccentSubtle
                    done -> LobbyColors.Elevated
                    else -> LobbyColors.Muted
                },
                shape = shape,
                border = BorderStroke(
                    1.dp,
                    if (current) LobbyColors.Accent.copy(alpha = 0.50f) else LobbyColors.Border,
                ),
                modifier = Modifier
                    .clip(shape)
                    .then(
                        if (canStepBack) {
                            Modifier.clickable(
                                interactionSource = remember { MutableInteractionSource() },
                                indication = ripple(color = LobbyColors.Accent),
                                onClick = onStepBack,
                            )
                        } else {
                            Modifier
                        },
                    ),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 11.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (done) {
                        Icon(
                            imageVector = LobbyIcons.Check,
                            contentDescription = null,
                            tint = LobbyColors.Success,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                    Text(
                        text = chipLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = when {
                            current -> LobbyColors.Foreground
                            done -> LobbyColors.ChromeSecondary
                            else -> LobbyColors.MutedForeground
                        },
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
private fun QuestionHeader(title: String, subtitle: String) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.titleLarge,
            color = LobbyColors.Foreground,
        )
        Text(
            text = subtitle,
            style = MaterialTheme.typography.bodyMedium,
            color = LobbyColors.MutedForeground,
        )
    }
}

@Composable
private fun LobbyPrimaryButton(
    label: String,
    busy: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val active = enabled && !busy
    val shape = RoundedCornerShape(LobbyRadius.Control)
    Surface(
        color = if (active) LobbyColors.Primary else LobbyColors.Elevated,
        shape = shape,
        border = BorderStroke(
            1.dp,
            if (active) Color.White.copy(alpha = 0.14f) else LobbyColors.Border,
        ),
        modifier = Modifier
            .fillMaxWidth()
            .height(52.dp)
            .clip(shape)
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = ripple(color = Color.White),
                enabled = active,
                onClick = onClick,
            ),
    ) {
        Row(
            modifier = Modifier.fillMaxSize(),
            horizontalArrangement = Arrangement.Center,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (busy) {
                CircularProgressIndicator(
                    modifier = Modifier.size(16.dp),
                    strokeWidth = 2.dp,
                    color = LobbyColors.Foreground,
                )
                Spacer(Modifier.width(10.dp))
            }
            Text(
                text = label,
                style = MaterialTheme.typography.labelLarge,
                color = if (active || busy) LobbyColors.Foreground else LobbyColors.MutedForeground,
            )
        }
    }
}

@Composable
private fun LobbySecondaryButton(
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val shape = RoundedCornerShape(LobbyRadius.Control)
    Surface(
        color = LobbyColors.Elevated,
        shape = shape,
        border = BorderStroke(1.dp, LobbyColors.Border),
        modifier = Modifier
            .fillMaxWidth()
            .height(48.dp)
            .clip(shape)
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = ripple(color = LobbyColors.Accent),
                enabled = enabled,
                onClick = onClick,
            ),
    ) {
        Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelLarge,
                color = if (enabled) LobbyColors.Foreground else LobbyColors.MutedForeground,
            )
        }
    }
}
