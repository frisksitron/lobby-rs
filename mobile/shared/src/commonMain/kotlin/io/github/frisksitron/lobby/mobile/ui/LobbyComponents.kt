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
import androidx.compose.foundation.layout.fillMaxHeight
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
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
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
        color = LobbyColors.InputBg,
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

private const val BANNER_DIMMED_OPACITY = 0.36f

/**
 * Desktop's full-bleed banner (`crates/lobby-desktop/src/components/banner/mod.rs`):
 * 100% opaque image (0.36 dimmed, no opaque backing when dimmed) or solid `#2D3047` default
 * backdrop (`banner_default`), inset by `1.dp` with concentric inner corners so no pixel leaks
 * past the rim.
 */
@Composable
fun FullBleedBannerBackdrop(
    bitmap: ImageBitmap?,
    cornerRadius: Dp,
    dimmed: Boolean = false,
    fallbackColor: Color = LobbyColors.BannerDefault,
    modifier: Modifier = Modifier,
) {
    val innerRadius = LobbyRadius.nested(cornerRadius, 1.dp)
    val innerShape = RoundedCornerShape(innerRadius)
    val opacity = if (dimmed) BANNER_DIMMED_OPACITY else 1f

    Box(
        modifier = modifier
            .padding(1.dp)
            .clip(innerShape)
            .background(if (bitmap == null) fallbackColor.copy(alpha = opacity) else Color.Transparent),
    ) {
        if (bitmap != null) {
            Image(
                bitmap = bitmap,
                contentDescription = null,
                contentScale = ContentScale.Crop,
                alpha = opacity,
                modifier = Modifier.fillMaxSize(),
            )
        }
    }
}

/**
 * Text over a full-bleed banner, matching desktop's `banner_shadowed` drop shadow so labels stay
 * legible over bright custom pictures without dimming the banner image.
 */
@Composable
fun BannerShadowedText(
    text: String,
    style: TextStyle,
    color: Color = LobbyColors.Foreground,
    fontWeight: FontWeight? = null,
    shadowed: Boolean = true,
    maxLines: Int = 1,
    overflow: TextOverflow = TextOverflow.Ellipsis,
    modifier: Modifier = Modifier,
) {
    val effectiveStyle = if (shadowed) {
        style.copy(
            fontWeight = fontWeight ?: style.fontWeight,
            shadow = Shadow(
                color = Color.Black.copy(alpha = 0.90f),
                offset = Offset(0f, 1.5f),
                blurRadius = 3f,
            ),
        )
    } else {
        style.copy(fontWeight = fontWeight ?: style.fontWeight)
    }
    Text(
        text = text,
        style = effectiveStyle,
        color = color,
        maxLines = maxLines,
        overflow = overflow,
        modifier = modifier,
    )
}

/**
 * Desktop's `RadioSwitch` (`crates/lobby-desktop/src/ui/radio_switch.rs`):
 * `Muted` track with 1dp border and dividers, `Primary` (`#58359D`) active segment.
 */
@Composable
fun <T> LobbyRadioSwitch(
    options: List<Pair<T, String>>,
    selected: T,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
) {
    val shape = RoundedCornerShape(LobbyRadius.Control)
    Surface(
        color = LobbyColors.Muted,
        shape = shape,
        border = BorderStroke(1.dp, LobbyColors.Border),
        modifier = modifier
            .fillMaxWidth()
            .height(40.dp),
    ) {
        Row(modifier = Modifier.fillMaxSize()) {
            options.forEachIndexed { idx, (value, label) ->
                if (idx > 0) {
                    Box(
                        modifier = Modifier
                            .width(1.dp)
                            .fillMaxHeight()
                            .background(LobbyColors.Border),
                    )
                }
                val isSelected = value == selected
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxHeight()
                        .background(if (isSelected) LobbyColors.Primary else Color.Transparent)
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = ripple(color = LobbyColors.Accent),
                            onClick = { onSelect(value) },
                        )
                        .padding(horizontal = 6.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                        color = if (isSelected) LobbyColors.Foreground else LobbyColors.ChromeSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

/**
 * Desktop's `presence_badge_on` (`crates/lobby-desktop/src/components/members/avatar.rs`):
 * green dot when online, amber crescent when idle, red dot with light bar for DND, grey offline.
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
                .background(LobbyColors.LiveRed),
            contentAlignment = Alignment.Center,
        ) {
            Box(
                modifier = Modifier
                    .width(size * 0.55f)
                    .height((size * 0.20f).coerceAtLeast(1.5.dp))
                    .clip(CircleShape)
                    .background(LobbyColors.Foreground),
            )
        }
        MobilePresence.OFFLINE -> Box(
            modifier = modifier
                .size(size)
                .clip(CircleShape)
                .background(LobbyColors.MutedForeground.copy(alpha = 0.70f)),
        )
    }
}
