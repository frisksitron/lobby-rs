package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import uniffi.lobby_ffi.MobilePresence
import kotlin.math.roundToInt

private val STOP_WORDS = setOf("the", "a", "an", "our", "my")

/** Exact FNV-1a + 64-bit finalizer from `crates/lobby-desktop/src/components/avatar.rs`. */
private fun stableHash(text: String): ULong {
    var h = 0xcbf29ce484222325uL
    for (b in text.encodeToByteArray()) {
        h = (h xor (b.toUByte().toULong())) * 0x00000100000001b3uL
    }
    h = h xor (h shr 33)
    h *= 0xff51afd7ed558ccduL
    h = h xor (h shr 33)
    h *= 0xc4ceb9fe1a85ec53uL
    return h xor (h shr 33)
}

fun lobbyInitials(name: String): String {
    val words = name.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
    val skipped = words.dropWhile { it.lowercase() in STOP_WORDS }
    val source = skipped.ifEmpty { words }
    val result = source.take(2).mapNotNull { it.firstOrNull()?.uppercaseChar() }.joinToString("")
    return result.ifEmpty { "L" }
}

private data class IdentityPalette(val bg: Color, val fg: Color, val border: Color)

// 12 calibrated identity palettes matching desktop's OKLCH (0.42/0.93/0.48) Member avatars.
private val MEMBER_PALETTES = listOf(
    IdentityPalette(Color(0xFF6B3E44), Color(0xFFF6DFE2), Color(0xFF814C53)),
    IdentityPalette(Color(0xFF6A4535), Color(0xFFF6E3DA), Color(0xFF805441)),
    IdentityPalette(Color(0xFF5F4E30), Color(0xFFF2E9D6), Color(0xFF74603C)),
    IdentityPalette(Color(0xFF495534), Color(0xFFE6EEDB), Color(0xFF5A6840)),
    IdentityPalette(Color(0xFF355943), Color(0xFFD9F1E2), Color(0xFF426D53)),
    IdentityPalette(Color(0xFF2E5854), Color(0xFFD6F0ED), Color(0xFF3A6C67)),
    IdentityPalette(Color(0xFF315263), Color(0xFFD9ECF5), Color(0xFF3E657A)),
    IdentityPalette(Color(0xFF3D4A6B), Color(0xFFDFE7F8), Color(0xFF4C5C83)),
    IdentityPalette(Color(0xFF4E436D), Color(0xFFE8E2F9), Color(0xFF605386)),
    IdentityPalette(Color(0xFF5E3F69), Color(0xFFF1E0F6), Color(0xFF734E81)),
    IdentityPalette(Color(0xFF693D5B), Color(0xFFF6DFEE), Color(0xFF804B6F)),
    IdentityPalette(Color(0xFF6D3D4E), Color(0xFFF7DFE7), Color(0xFF844B5F)),
)

@Composable
fun MemberAvatar(
    name: String,
    size: Dp = 32.dp,
    speaking: Boolean = false,
    presence: MobilePresence? = null,
    presenceCutout: Color = LobbyColors.Sheet,
    modifier: Modifier = Modifier,
) {
    val slot = (stableHash(name) % MEMBER_PALETTES.size.toULong()).toInt()
    val palette = MEMBER_PALETTES[slot]
    val text = remember(name) { lobbyInitials(name) }
    val fontSize = ((size.value * if (text.length > 1) 0.40f else 0.48f).roundToInt()).sp

    Box(modifier = modifier.size(size), contentAlignment = Alignment.Center) {
        Box(
            modifier = Modifier
                .size(size)
                .clip(CircleShape)
                .background(palette.bg)
                .border(
                    width = if (speaking) 2.dp else 1.dp,
                    color = if (speaking) LobbyColors.Success else palette.border,
                    shape = CircleShape,
                ),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = text,
                color = palette.fg,
                fontSize = fontSize,
                fontWeight = FontWeight.SemiBold,
                lineHeight = fontSize,
            )
        }
        if (presence != null) {
            val dotColor = when (presence) {
                MobilePresence.ONLINE -> LobbyColors.Success
                MobilePresence.IDLE -> LobbyColors.IdleYellow
                MobilePresence.DND -> LobbyColors.Danger
                MobilePresence.OFFLINE -> LobbyColors.MutedForeground
            }
            Box(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .offset(x = 1.dp, y = 1.dp)
                    .size(10.dp)
                    .clip(CircleShape)
                    .background(presenceCutout)
                    .padding(1.5.dp)
                    .clip(CircleShape)
                    .background(dotColor),
            )
        }
    }
}

/** Lobby's signature `#272A39` field (`CONTROL_RADIUS`, hairline border, lavender caret). */
@Composable
fun LobbyTextField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    singleLine: Boolean = true,
    maxLines: Int = if (singleLine) 1 else 5,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    keyboardActions: KeyboardActions = KeyboardActions.Default,
    trailing: (@Composable () -> Unit)? = null,
) {
    val interactionSource = remember { MutableInteractionSource() }
    val focused by interactionSource.collectIsFocusedAsState()
    val borderColor = if (focused) LobbyColors.MutedForeground else LobbyColors.ComposerBorder

    Surface(
        color = LobbyColors.Composer,
        shape = RoundedCornerShape(LobbyRadius.Control),
        border = BorderStroke(1.dp, borderColor),
        modifier = modifier,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 54.dp)
                .padding(start = 16.dp, end = if (trailing != null) 8.dp else 16.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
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
    Box(
        modifier = modifier
            .size(size)
            .clip(shape)
            .background(containerColor)
            .then(
                if (borderColor != null) Modifier.border(1.dp, borderColor, shape) else Modifier,
            )
            .clickable(enabled = enabled, onClick = onClick),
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
 * inset by `1.dp` with a nested corner radius so no bright pixel leaks past the rim, drawn at
 * `0.60` opacity (dimmed to `0.24` offline) under a left-to-right scrim back into `surface`.
 *
 * On wide mobile rows whose aspect ratio exceeds the banner's natural crop (desktop banners are
 * `408 x 84`, ~4.86:1), the image is right-aligned at its natural aspect ratio and faded smoothly
 * from `surface` (100% -> 76% -> 13%) so the artwork is never vertically cropped or zoomed.
 */
@Composable
fun RightFadeBannerBackdrop(
    bitmap: ImageBitmap,
    surface: Color,
    cornerRadius: Dp,
    dimmed: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val innerRadius = (cornerRadius - 1.dp).coerceAtLeast(0.dp)
    val innerShape = RoundedCornerShape(innerRadius)
    val opacity = if (dimmed) BANNER_OPACITY * BANNER_OFFLINE_SCALE else BANNER_OPACITY
    val imgRatio = if (bitmap.height > 0) {
        (bitmap.width.toFloat() / bitmap.height.toFloat()).coerceIn(1f, 6f)
    } else {
        408f / 84f
    }

    BoxWithConstraints(
        modifier = modifier
            .padding(1.dp)
            .clip(innerShape)
            .background(surface),
    ) {
        val naturalW = maxHeight * imgRatio
        val rightAligned = imgRatio > 1.5f && maxWidth > naturalW + 1.dp
        val scrim = remember(surface, rightAligned) {
            if (rightAligned) {
                Brush.horizontalGradient(
                    0.00f to surface,
                    0.22f to surface.copy(alpha = BANNER_LEFT_ALPHA),
                    0.96f to surface.copy(alpha = BANNER_RIGHT_ALPHA),
                )
            } else {
                Brush.horizontalGradient(
                    0.10f to surface.copy(alpha = BANNER_LEFT_ALPHA),
                    0.96f to surface.copy(alpha = BANNER_RIGHT_ALPHA),
                )
            }
        }
        val imageBoxModifier = if (rightAligned) {
            Modifier
                .align(Alignment.CenterEnd)
                .width(naturalW)
                .fillMaxHeight()
        } else {
            Modifier.fillMaxSize()
        }
        Box(modifier = imageBoxModifier) {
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
}

@Composable
fun PresenceDot(
    presence: MobilePresence,
    size: Dp = 10.dp,
    modifier: Modifier = Modifier,
) {
    val color = when (presence) {
        MobilePresence.ONLINE -> LobbyColors.Success
        MobilePresence.IDLE -> LobbyColors.IdleYellow
        MobilePresence.DND -> LobbyColors.Danger
        MobilePresence.OFFLINE -> LobbyColors.MutedForeground.copy(alpha = 0.55f)
    }
    Box(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
            .background(color),
    )
}
