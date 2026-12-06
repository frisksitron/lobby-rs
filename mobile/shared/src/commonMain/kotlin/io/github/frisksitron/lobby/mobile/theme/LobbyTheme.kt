package io.github.frisksitron.lobby.mobile.theme

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.frisksitron.lobby.mobile.lobbyFontFamily

/**
 * Lobby's visual tokens, matching `crates/lobby-desktop/themes/look.json`,
 * `ui/surface.rs`, and `components/tokens.rs`.
 */
object LobbyColors {
    val Background = Color(0xFF0B0E17)
    val Sheet = Color(0xFF1A1C2C)
    val Popover = Color(0xFF1A1D2A)
    val Muted = Color(0xFF1D202D)
    val Elevated = Color(0xFF272A39)
    val ElevatedHover = Color(0xFF323646)
    val EditorBg = Color(0xFF05070E)

    val OwnMessage = Color(0xFF58359D)
    val OtherMessage = Color(0xFF272A39)
    val Composer = Color(0xFF272A39)

    // `sidebar.blend(rgb(0x3d2a70).opacity(0.8))` from desktop `voice_bar::card_surface`.
    val VoiceCard = Color(0xFF362762)
    val VoiceCardBorder = Color(0x33C3B0FD)
    val VoiceControlWell = Color(0x47000000)
    val VoiceControlActive = Color(0x38FFFFFF)
    val VoiceJoinRing = Color(0x8CEEF0F6)

    val Primary = Color(0xFF58359D)
    val PrimaryHover = Color(0xFF6441AE)
    val Accent = Color(0xFFC3B0FD)
    val AccentSubtle = Color(0xFF35275F)
    val Foreground = Color(0xFFEEF0F6)
    val ChromeSecondary = Color(0xFFCCCFDC)
    val MutedForeground = Color(0xFFA8ACBB)
    val OwnMeta = Color(0xA6EEF0F6)

    val Border = Color(0x14FFFFFF)
    val BubbleBorder = Color(0x14FFFFFF)
    val OwnBubbleBorder = Color(0x1FFFFFFF)
    val ComposerBorder = Color(0x1AFFFFFF)
    val InputBorder = Color(0x29FFFFFF)

    val Success = Color(0xFF5EDB81)
    val OnSuccess = Color(0xFF071B0C)
    val IdleYellow = Color(0xFFF2CE59)
    val Warning = Color(0xFFFAAB3F)
    val Danger = Color(0xFFFF7485)
    val DangerSurface = Color(0xFF4D1B21)
    val DangerText = Color(0xFFFF99A3)
}

object LobbyRadius {
    val Control = 10.dp
    val Chat = 14.dp
    val Joined = 5.dp
    val Page = 14.dp
    val Surface = 18.dp
}

private val LobbyDarkScheme = darkColorScheme(
    primary = LobbyColors.Primary,
    onPrimary = LobbyColors.Foreground,
    primaryContainer = LobbyColors.AccentSubtle,
    onPrimaryContainer = LobbyColors.Foreground,
    secondary = LobbyColors.Accent,
    onSecondary = Color(0xFF171226),
    secondaryContainer = LobbyColors.Elevated,
    onSecondaryContainer = LobbyColors.Foreground,
    background = LobbyColors.Background,
    onBackground = LobbyColors.Foreground,
    surface = LobbyColors.Sheet,
    onSurface = LobbyColors.Foreground,
    surfaceVariant = LobbyColors.Muted,
    onSurfaceVariant = LobbyColors.MutedForeground,
    outline = LobbyColors.InputBorder,
    outlineVariant = LobbyColors.Border,
    error = LobbyColors.Danger,
    onError = Color(0xFF250E10),
    errorContainer = LobbyColors.DangerSurface,
    onErrorContainer = LobbyColors.DangerText,
)

@Composable
fun LobbyTheme(content: @Composable () -> Unit) {
    val figtree = remember { lobbyFontFamily() }
    val typography = remember(figtree) {
        Typography(
            headlineMedium = TextStyle(
                fontFamily = figtree,
                fontWeight = FontWeight.Bold,
                fontSize = 26.sp,
                lineHeight = 32.sp,
                letterSpacing = (-0.3).sp,
            ),
            titleLarge = TextStyle(
                fontFamily = figtree,
                fontWeight = FontWeight.SemiBold,
                fontSize = 22.sp,
                lineHeight = 28.sp,
                letterSpacing = (-0.2).sp,
            ),
            titleMedium = TextStyle(
                fontFamily = figtree,
                fontWeight = FontWeight.SemiBold,
                fontSize = 18.sp,
                lineHeight = 24.sp,
            ),
            titleSmall = TextStyle(
                fontFamily = figtree,
                fontWeight = FontWeight.SemiBold,
                fontSize = 15.5.sp,
                lineHeight = 21.sp,
            ),
            bodyLarge = TextStyle(
                fontFamily = figtree,
                fontWeight = FontWeight.Normal,
                fontSize = 16.sp,
                lineHeight = 23.sp,
            ),
            bodyMedium = TextStyle(
                fontFamily = figtree,
                fontWeight = FontWeight.Normal,
                fontSize = 15.sp,
                lineHeight = 21.sp,
            ),
            bodySmall = TextStyle(
                fontFamily = figtree,
                fontWeight = FontWeight.Normal,
                fontSize = 13.5.sp,
                lineHeight = 19.sp,
            ),
            labelLarge = TextStyle(
                fontFamily = figtree,
                fontWeight = FontWeight.SemiBold,
                fontSize = 15.sp,
                lineHeight = 20.sp,
            ),
            labelMedium = TextStyle(
                fontFamily = figtree,
                fontWeight = FontWeight.Medium,
                fontSize = 13.5.sp,
                lineHeight = 18.sp,
            ),
            labelSmall = TextStyle(
                fontFamily = figtree,
                fontWeight = FontWeight.Medium,
                fontSize = 12.sp,
                lineHeight = 16.sp,
            ),
        )
    }

    MaterialTheme(
        colorScheme = LobbyDarkScheme,
        typography = typography,
        content = content,
    )
}
