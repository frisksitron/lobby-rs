package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import uniffi.lobby_ffi.MobilePresence

/** Desktop's `IconDisc` (`components/icon_disc.rs`): glyph centered on a soft tinted circle. */
@Composable
fun LobbyIconDisc(
    icon: ImageVector,
    size: Dp = 56.dp,
    accent: Color? = LobbyColors.Accent,
    modifier: Modifier = Modifier,
) {
    val discColor = accent?.copy(alpha = 0.14f) ?: LobbyColors.Elevated
    val glyphColor = accent ?: LobbyColors.MutedForeground
    Box(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
            .background(discColor)
            .border(1.dp, (accent ?: Color.White).copy(alpha = 0.16f), CircleShape),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = glyphColor,
            modifier = Modifier.size((size.value * 0.46f).dp),
        )
    }
}

/** Lobby's signature `#272A39` field (`CONTROL_RADIUS`, lavender focus ring, lavender caret). */
@Suppress("DEPRECATION")
@Composable
fun LobbyTextField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    isError: Boolean = false,
    singleLine: Boolean = true,
    maxLines: Int = if (singleLine) 1 else 5,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    keyboardActions: KeyboardActions = KeyboardActions.Default,
    leading: (@Composable () -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
) {
    val interactionSource = remember { MutableInteractionSource() }
    val focused by interactionSource.collectIsFocusedAsState()
    val borderColor = when {
        isError -> LobbyColors.Danger
        focused -> LobbyColors.Accent.copy(alpha = 0.72f)
        else -> LobbyColors.InputBorder
    }

    Surface(
        color = LobbyColors.Composer,
        shape = RoundedCornerShape(LobbyRadius.Control),
        border = BorderStroke(if (focused || isError) 1.5.dp else 1.dp, borderColor),
        modifier = modifier,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 52.dp)
                .padding(
                    start = if (leading != null) 10.dp else 16.dp,
                    end = if (trailing != null) 8.dp else 16.dp,
                    top = 6.dp,
                    bottom = 6.dp,
                ),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (leading != null) {
                leading()
            }
            Box(
                modifier = Modifier
                    .weight(1f)
                    .padding(vertical = 4.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (value.isEmpty()) {
                    Text(
                        text = placeholder,
                        style = MaterialTheme.typography.bodyLarge,
                        color = LobbyColors.MutedForeground,
                    )
                }
                BasicTextField(
                    value = value,
                    onValueChange = onValueChange,
                    enabled = enabled,
                    singleLine = singleLine,
                    maxLines = maxLines,
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = LobbyColors.Foreground),
                    cursorBrush = SolidColor(LobbyColors.Accent),
                    keyboardOptions = keyboardOptions,
                    keyboardActions = keyboardActions,
                    interactionSource = interactionSource,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (trailing != null) {
                trailing()
            }
        }
    }
}

@Composable
fun LobbyIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    containerColor: Color = Color.Transparent,
    contentColor: Color = LobbyColors.ChromeSecondary,
    borderColor: Color? = null,
    size: Dp = 46.dp,
    iconSize: Dp = 22.dp,
    cornerRadius: Dp = LobbyRadius.Control,
    enabled: Boolean = true,
) {
    val shape = RoundedCornerShape(cornerRadius)
    val interactionSource = remember { MutableInteractionSource() }
    Box(
        modifier = modifier
            .size(size)
            .clip(shape)
            .background(containerColor)
            .then(
                if (borderColor != null) Modifier.border(1.dp, borderColor, shape) else Modifier,
            )
            .clickable(
                interactionSource = interactionSource,
                indication = ripple(color = LobbyColors.Accent),
                enabled = enabled,
                onClick = onClick,
            ),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = contentDescription,
            tint = if (enabled) contentColor else contentColor.copy(alpha = 0.4f),
            modifier = Modifier.size(iconSize),
        )
    }
}

private const val BANNER_OPACITY = 0.60f
private const val BANNER_LEFT_ALPHA = 0.76f
private const val BANNER_RIGHT_ALPHA = 0.13f
private const val BANNER_OFFLINE_SCALE = 0.40f

/**
 * Desktop's `right_fade_banner` (`crates/lobby-desktop/src/components/banner.rs`):
 * fills the entire container with `ContentScale.Crop`, inset by `1.dp` with a nested corner
 * radius so no bright pixel leaks past the rim, drawn at `0.60` opacity (dimmed to `0.24`
 * offline) under a left-to-right scrim back into `surface`.
 */
@Composable
fun RightFadeBannerBackdrop(
    bitmap: ImageBitmap,
    surface: Color,
    cornerRadius: Dp,
    dimmed: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val innerRadius = LobbyRadius.nested(cornerRadius, 1.dp)
    val innerShape = RoundedCornerShape(innerRadius)
    val opacity = if (dimmed) BANNER_OPACITY * BANNER_OFFLINE_SCALE else BANNER_OPACITY
    val scrim = remember(surface) {
        Brush.horizontalGradient(
            0.10f to surface.copy(alpha = BANNER_LEFT_ALPHA),
            0.96f to surface.copy(alpha = BANNER_RIGHT_ALPHA),
        )
    }

    Box(
        modifier = modifier
            .padding(1.dp)
            .clip(innerShape)
            .background(surface),
    ) {
        Image(
            bitmap = bitmap,
            contentDescription = null,
            contentScale = ContentScale.Crop,
            alpha = opacity,
            modifier = Modifier.fillMaxSize(),
        )
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(scrim),
        )
    }
}

/**
 * Desktop's `presence_badge_on` (`crates/lobby-desktop/src/components/member_avatar.rs`):
 * green dot when online, amber crescent when idle, red dot with bar for DND, grey when offline.
 */
@Composable
fun PresenceDot(
    presence: MobilePresence,
    size: Dp = 9.dp,
    cutout: Color = LobbyColors.Sheet,
    modifier: Modifier = Modifier,
) {
    when (presence) {
        MobilePresence.ONLINE -> Box(
            modifier = modifier
                .size(size)
                .clip(CircleShape)
                .background(LobbyColors.Success),
        )
        MobilePresence.IDLE -> Box(
            modifier = modifier
                .size(size)
                .clip(CircleShape)
                .background(LobbyColors.IdleYellow),
        ) {
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .size(size * 0.55f)
                    .clip(CircleShape)
                    .background(cutout),
            )
        }
        MobilePresence.DND -> Box(
            modifier = modifier
                .size(size)
                .clip(CircleShape)
                .background(LobbyColors.Danger),
            contentAlignment = Alignment.Center,
        ) {
            Box(
                modifier = Modifier
                    .width(size * 0.55f)
                    .height((size * 0.20f).coerceAtLeast(1.5.dp))
                    .clip(CircleShape)
                    .background(LobbyColors.Background),
            )
        }
        MobilePresence.OFFLINE -> Box(
            modifier = modifier
                .size(size)
                .clip(CircleShape)
                .background(LobbyColors.MutedForeground.copy(alpha = 0.55f)),
        )
    }
}
