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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.frisksitron.lobby.mobile.model.AppScreen
import io.github.frisksitron.lobby.mobile.model.AppUiState
import io.github.frisksitron.lobby.mobile.model.LocalBannerCache
import io.github.frisksitron.lobby.mobile.model.LocalLobbyImageLoader
import io.github.frisksitron.lobby.mobile.model.LobbyAppModel
import io.github.frisksitron.lobby.mobile.model.rememberBannerBitmap
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import io.github.frisksitron.lobby.mobile.theme.LobbyTheme
import uniffi.lobby_ffi.MobileLobby

@Composable
fun LobbyApp(model: LobbyAppModel = viewModel { LobbyAppModel() }) {
    val state by model.state.collectAsState()
    val speakerphoneOn by model.speakerphoneOn.collectAsState()
    val audioRouteLabel by model.audioRouteLabel.collectAsState()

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
                when (val screen = state.screen) {
                    is AppScreen.Home -> HomeScreen(
                        state = state,
                        onAddLobby = { model.startEntry() },
                        onOpenLobby = { model.openSavedLobby(it) },
                        onRemoveLobby = { model.removeSavedLobby(it) },
                    )

                    is AppScreen.Entry -> EntryScreen(
                        view = screen.view,
                        onCancel = { model.cancelEntry() },
                        onConnectAddress = { model.entryConnect(it) },
                        onEdited = { model.entryEdited() },
                        onSendCode = { model.entrySendCode(it) },
                        onResend = { model.entryResendCode() },
                        onSubmitCode = { model.entrySubmitCode(it) },
                        onPickName = { model.entryPickName(it) },
                        onCheckNow = { model.entryCheckNow() },
                        onBack = { model.entryBack() },
                    )

                    is AppScreen.Chat -> ChatScreen(
                        snapshot = screen.snapshot,
                        draft = state.drafts[screen.snapshot.origin].orEmpty(),
                        onDraftChange = { model.updateDraft(screen.snapshot.origin, it) },
                        voiceNotice = state.voiceNotice,
                        speakerphoneOn = speakerphoneOn,
                        audioRouteLabel = audioRouteLabel,
                        onBackToLobbies = { model.backToLobbies() },
                        onSendMessage = { model.sendMessage(it) },
                        onLoadOlder = { model.loadOlderMessages() },
                        onRetry = { model.retryConnection() },
                        onJoinVoice = { model.joinVoice() },
                        onLeaveVoice = { model.leaveVoice() },
                        onToggleMute = { model.toggleMute() },
                        onToggleDeafen = { model.toggleDeafen() },
                        onToggleSpeakerphone = { model.toggleSpeakerphone() },
                        onDismissVoiceNotice = { model.dismissVoiceNotice() },
                        onVouch = { model.vouch(it) },
                        onDecline = { model.decline(it) },
                        onSignOut = { model.signOut() },
                        onSignInAgain = { model.startEntry(prefillAddress = screen.snapshot.origin) },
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
            Surface(
                color = LobbyColors.Primary,
                shape = RoundedCornerShape(LobbyRadius.Control),
                modifier = Modifier
                    .heightIn(min = 46.dp)
                    .clip(RoundedCornerShape(LobbyRadius.Control))
                    .clickable(onClick = onAddLobby),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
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
                        text = "Add Lobby",
                        style = MaterialTheme.typography.labelLarge,
                        color = LobbyColors.Foreground,
                    )
                }
            }
        }

        // Rounded `#0B0E17` Page Surface
        Surface(
            color = LobbyColors.Background,
            shape = RoundedCornerShape(topStart = LobbyRadius.Page, topEnd = LobbyRadius.Page),
            border = BorderStroke(1.dp, LobbyColors.Border),
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .padding(horizontal = 6.dp),
        ) {
            LazyColumn(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(horizontal = 14.dp, vertical = 18.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (state.bannerError != null) {
                    item {
                        Surface(
                            color = LobbyColors.DangerSurface,
                            shape = RoundedCornerShape(LobbyRadius.Control),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(
                                text = state.bannerError,
                                style = MaterialTheme.typography.bodySmall,
                                color = LobbyColors.DangerText,
                                modifier = Modifier.padding(14.dp),
                            )
                        }
                    }
                }

                if (state.savedLobbies.isEmpty()) {
                    item {
                        Spacer(Modifier.height(48.dp))
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 16.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(14.dp),
                        ) {
                            Text(
                                text = "Welcome to Lobby",
                                style = MaterialTheme.typography.titleLarge,
                                color = LobbyColors.Foreground,
                            )
                            Text(
                                text = "Enter your friend group's Lobby address to sign in with a Magic Code.",
                                style = MaterialTheme.typography.bodyMedium,
                                color = LobbyColors.MutedForeground,
                            )
                            Spacer(Modifier.height(8.dp))
                            Surface(
                                color = LobbyColors.Primary,
                                shape = RoundedCornerShape(LobbyRadius.Control),
                                modifier = Modifier
                                    .heightIn(min = 52.dp)
                                    .clip(RoundedCornerShape(LobbyRadius.Control))
                                    .clickable(onClick = onAddLobby),
                            ) {
                                Box(
                                    modifier = Modifier.padding(horizontal = 24.dp, vertical = 14.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(
                                        text = "Join a Lobby",
                                        style = MaterialTheme.typography.labelLarge,
                                        color = LobbyColors.Foreground,
                                    )
                                }
                            }
                        }
                    }
                } else {
                    items(state.savedLobbies, key = { it.origin }) { lobby ->
                        SavedLobbyCard(
                            lobby = lobby,
                            onClick = { onOpenLobby(lobby.origin) },
                            onRemove = { onRemoveLobby(lobby.origin) },
                        )
                    }
                }

                item {
                    Spacer(Modifier.height(10.dp))
                    Text(
                        text = "Lobby ${state.clientVersion}",
                        style = MaterialTheme.typography.labelSmall,
                        color = LobbyColors.MutedForeground.copy(alpha = 0.65f),
                        modifier = Modifier.padding(start = 4.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun SavedLobbyCard(
    lobby: MobileLobby,
    onClick: () -> Unit,
    onRemove: () -> Unit,
) {
    val banner = rememberBannerBitmap(lobby.origin, lobby.iconBlobId)
    val shape = RoundedCornerShape(LobbyRadius.Page)
    val rimColor = if (banner != null) Color.White.copy(alpha = 0.12f) else LobbyColors.Border

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(78.dp)
            .clip(shape)
            .background(LobbyColors.Sheet)
            .clickable(onClick = onClick),
    ) {
        if (banner != null) {
            RightFadeBannerBackdrop(
                bitmap = banner,
                surface = LobbyColors.Sheet,
                cornerRadius = LobbyRadius.Page,
                modifier = Modifier.fillMaxSize(),
            )
        }
        Row(
            modifier = Modifier
                .fillMaxSize()
                .padding(start = 18.dp, end = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = lobby.name,
                    style = MaterialTheme.typography.titleMedium,
                    color = LobbyColors.Foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = lobby.origin.removePrefix("https://").removePrefix("http://"),
                    style = MaterialTheme.typography.bodySmall,
                    color = if (banner != null) LobbyColors.ChromeSecondary else LobbyColors.MutedForeground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            LobbyIconButton(
                icon = LobbyIcons.Close,
                contentDescription = "Remove",
                onClick = onRemove,
                containerColor = if (banner != null) Color(0x550B0E17) else Color.Transparent,
                contentColor = LobbyColors.ChromeSecondary,
                size = 44.dp,
                iconSize = 20.dp,
            )
            Icon(
                imageVector = LobbyIcons.ChevronRight,
                contentDescription = null,
                tint = LobbyColors.ChromeSecondary,
                modifier = Modifier.size(22.dp),
            )
        }
        Box(
            modifier = Modifier
                .fillMaxSize()
                .border(1.dp, rimColor, shape),
        )
    }
}
