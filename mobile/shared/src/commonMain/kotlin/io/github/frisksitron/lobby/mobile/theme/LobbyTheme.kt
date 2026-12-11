package io.github.frisksitron.lobby.mobile.theme

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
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
    val ElevatedActive = Color(0xFF3C4052)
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
    val PrimaryActive = Color(0xFF4C2C8B)
    val Accent = Color(0xFFC3B0FD)
    val AccentSubtle = Color(0xFF35275F)
    val Foreground = Color(0xFFEEF0F6)
    val ChromeSecondary = Color(0xFFCCCFDC)
    val MutedForeground = Color(0xFFA8ACBB)
    val OwnMeta = Color(0xB3EEF0F6)

    val MentionChipBg = Color(0x2E8C6BE8)
    val OwnMentionChipBg = Color(0x30FFFFFF)
    val MentionBubbleBg = Color(0xFF2E2A45)
    val MentionBubbleBorder = Color(0x4DC3B0FD)
    val JumpHighlight = Color(0x2E58359D)

    val Border = Color(0x14FFFFFF)
    val BubbleBorder = Color(0x14FFFFFF)
    val OwnBubbleBorder = Color(0x1FFFFFFF)
    val ComposerBorder = Color(0x1AFFFFFF)
    val InputBorder = Color(0x29FFFFFF)

    val Success = Color(0xFF5EDB81)
    val OnSuccess = Color(0xFF071B0C)
    val IdleYellow = Color(0xFFF2CE59)
    val Warning = Color(0xFFFAAB3F)
    val LiveRed = Color(0xFFFF645F)
    val Danger = Color(0xFFFF7485)
    val DangerSurface = Color(0xFF4D1B21)
    val DangerText = Color(0xFFFF99A3)

    // Desktop's 8 calibrated Lobby mark fills (`components/tokens.rs` `MARK_COLORS`), lifted
    // slightly for dark surfaces while preserving >= 4.5:1 contrast with white initials.
    val MarkPalette = listOf(
        Color(0xFFC9342B),
        Color(0xFFC25210),
        Color(0xFF9E6408),
        Color(0xFF1F8248),
        Color(0xFF10857D),
        Color(0xFF1776B5),
        Color(0xFF4D4DD1),
        Color(0xFFC92878),
    )
}

object LobbyRadius {
    val Control = 10.dp
    val Chat = 12.dp
    val Joined = 4.dp
    val Page = 12.dp
    val Surface = 18.dp
    val Pill = 999.dp

    /** Concentric inner corner radius matching desktop `ui::surface::nested_radius`. */
    fun nested(outer: Dp, inset: Dp): Dp = (outer - inset).coerceAtLeast(0.dp)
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
    surfaceContainer = LobbyColors.Sheet,
    surfaceContainerHigh = LobbyColors.Elevated,
    surfaceContainerHighest = LobbyColors.ElevatedHover,
    surfaceContainerLow = LobbyColors.Muted,
    surfaceContainerLowest = LobbyColors.Background,
    outline = LobbyColors.InputBorder,
    outlineVariant = LobbyColors.Border,
    error = LobbyColors.Danger,
    onError = Color(0xFF250E10),
    errorContainer = LobbyColors.DangerSurface,
    onErrorContainer = LobbyColors.DangerText,
)

private val LobbyShapes = Shapes(
    extraSmall = RoundedCornerShape(LobbyRadius.Joined),
    small = RoundedCornerShape(LobbyRadius.Control),
    medium = RoundedCornerShape(LobbyRadius.Page),
    large = RoundedCornerShape(LobbyRadius.Surface),
    extraLarge = RoundedCornerShape(24.dp),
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
        shapes = LobbyShapes,
        content = content,
    )
}
