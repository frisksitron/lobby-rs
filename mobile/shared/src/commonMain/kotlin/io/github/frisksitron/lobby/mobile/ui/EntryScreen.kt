package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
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
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.frisksitron.lobby.mobile.PlatformBackHandler
import io.github.frisksitron.lobby.mobile.model.rememberBannerBitmap
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import uniffi.lobby_ffi.MobileEntryStep
import uniffi.lobby_ffi.MobileEntryView
import uniffi.lobby_ffi.MobileResend
import uniffi.lobby_ffi.MobileSaidKind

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
    var address by remember { mutableStateOf(view.origin.orEmpty()) }
    var email by remember { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    var username by remember { mutableStateOf("") }

    LaunchedEffect(view.epoch) {
        view.fillEmail?.let { email = it }
        view.fillUsername?.let { username = it }
        if (view.step is MobileEntryStep.Code) {
            code = ""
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
        // Chrome bar
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            LobbyIconButton(
                icon = LobbyIcons.ChevronLeft,
                contentDescription = "Back",
                onClick = { if (view.step is MobileEntryStep.Address) onCancel() else onBack() },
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
                            .height(44.dp)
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
                        modifier = Modifier.padding(horizontal = 4.dp),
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

        // Rounded `#0B0E17` Page Surface matching desktop `auth.rs`
        Surface(
            color = LobbyColors.Background,
            shape = RoundedCornerShape(topStart = LobbyRadius.Page, topEnd = LobbyRadius.Page),
            border = BorderStroke(1.dp, LobbyColors.Border),
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .padding(horizontal = 6.dp),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 22.dp, vertical = 28.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                StepRail(step = view.step)
                Spacer(Modifier.height(12.dp))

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
                            keyboardOptions = KeyboardOptions(
                                keyboardType = KeyboardType.Uri,
                                imeAction = ImeAction.Go,
                            ),
                            keyboardActions = KeyboardActions(onGo = { onConnectAddress(address) }),
                        )
                        LobbyPrimaryButton(
                            label = "Continue",
                            busy = view.busy,
                            enabled = address.isNotBlank() && !view.held,
                            onClick = { onConnectAddress(address) },
                        )
                    }

                    is MobileEntryStep.Email -> {
                        QuestionHeader(
                            title = "What's your email?",
                            subtitle = "We'll send a one-time Magic Code to sign you in.",
                        )
                        LobbyTextField(
                            value = email,
                            onValueChange = {
                                email = it
                                onEdited()
                            },
                            placeholder = "you@example.com",
                            enabled = !view.busy,
                            keyboardOptions = KeyboardOptions(
                                keyboardType = KeyboardType.Email,
                                imeAction = ImeAction.Go,
                            ),
                            keyboardActions = KeyboardActions(onGo = { onSendCode(email) }),
                        )
                        LobbyPrimaryButton(
                            label = "Send Magic Code",
                            busy = view.busy,
                            enabled = email.isNotBlank() && !view.held,
                            onClick = { onSendCode(email) },
                        )
                    }

                    is MobileEntryStep.Code -> {
                        QuestionHeader(
                            title = "Enter your Magic Code",
                            subtitle = buildString {
                                append("Sent to ${step.email}")
                                view.codeLabel?.let { append(" · #$it") }
                            },
                        )
                        LobbyTextField(
                            value = code,
                            onValueChange = {
                                code = it
                                onEdited()
                            },
                            placeholder = "6-digit code",
                            enabled = !view.busy,
                            keyboardOptions = KeyboardOptions(
                                keyboardType = KeyboardType.Number,
                                imeAction = ImeAction.Done,
                            ),
                            keyboardActions = KeyboardActions(onDone = { onSubmitCode(code) }),
                        )
                        LobbyPrimaryButton(
                            label = "Verify Code",
                            busy = view.busy,
                            enabled = code.isNotBlank() && !view.held,
                            onClick = { onSubmitCode(code) },
                        )
                        LobbySecondaryButton(
                            label = when (view.resend) {
                                MobileResend.READY -> "Send a new code"
                                MobileResend.WAIT -> "Wait a moment to resend…"
                                MobileResend.CAPPED -> "Code limit reached"
                            },
                            enabled = !view.busy && view.resend == MobileResend.READY,
                            onClick = onResend,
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
                            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                            keyboardActions = KeyboardActions(onDone = { onPickName(username) }),
                        )
                        LobbyPrimaryButton(
                            label = if (step.isCreateLobby) "Set Up Lobby" else "Ask to Join",
                            busy = view.busy,
                            enabled = username.isNotBlank() && !view.held,
                            onClick = { onPickName(username) },
                        )
                    }

                    is MobileEntryStep.AwaitingVouch -> {
                        QuestionHeader(
                            title = "Waiting for a Vouch",
                            subtitle = "Any Member of ${view.lobbyName ?: "this Lobby"} can let you in. " +
                                "We check automatically every few seconds.",
                        )
                        LobbyPrimaryButton(
                            label = "Check now",
                            busy = view.busy,
                            enabled = true,
                            onClick = onCheckNow,
                        )
                    }

                    is MobileEntryStep.Closed -> {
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

                // Reserved feedback slot (desktop `auth.rs` rule: feedback never shifts layout)
                Box(modifier = Modifier.height(42.dp)) {
                    view.said?.let { said ->
                        val color = when (said.kind) {
                            MobileSaidKind.ERROR -> LobbyColors.DangerText
                            MobileSaidKind.NOTICE -> LobbyColors.Success
                            MobileSaidKind.INFO -> LobbyColors.Accent
                            MobileSaidKind.HINT -> LobbyColors.MutedForeground
                        }
                        Text(
                            text = said.message,
                            style = MaterialTheme.typography.bodySmall,
                            color = color,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun StepRail(step: MobileEntryStep) {
    val activeIdx = when (step) {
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
    Row(
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        labels.forEachIndexed { idx, label ->
            val current = idx == activeIdx
            val done = idx < activeIdx
            Surface(
                color = when {
                    current -> LobbyColors.AccentSubtle
                    done -> LobbyColors.Elevated
                    else -> LobbyColors.Muted
                },
                shape = RoundedCornerShape(LobbyRadius.Control),
                border = BorderStroke(
                    1.dp,
                    if (current) LobbyColors.Accent.copy(alpha = 0.45f) else LobbyColors.Border,
                ),
            ) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    color = when {
                        current -> LobbyColors.Foreground
                        done -> LobbyColors.ChromeSecondary
                        else -> LobbyColors.MutedForeground
                    },
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                )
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
    Surface(
        color = if (active) LobbyColors.Primary else LobbyColors.Elevated,
        shape = RoundedCornerShape(LobbyRadius.Control),
        modifier = Modifier
            .fillMaxWidth()
            .height(52.dp)
            .clip(RoundedCornerShape(LobbyRadius.Control))
            .clickable(enabled = active, onClick = onClick),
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
                color = if (active) LobbyColors.Foreground else LobbyColors.MutedForeground,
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
    Surface(
        color = LobbyColors.Elevated,
        shape = RoundedCornerShape(LobbyRadius.Control),
        border = BorderStroke(1.dp, LobbyColors.Border),
        modifier = Modifier
            .fillMaxWidth()
            .height(48.dp)
            .clip(RoundedCornerShape(LobbyRadius.Control))
            .clickable(enabled = enabled, onClick = onClick),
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
