package io.github.frisksitron.lobby.mobile.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import io.github.frisksitron.lobby.mobile.model.LobbyEmoteRequest
import io.github.frisksitron.lobby.mobile.model.LocalLobbyImageLoader
import io.github.frisksitron.lobby.mobile.openExternalUrl
import io.github.frisksitron.lobby.mobile.theme.LobbyColors
import io.github.frisksitron.lobby.mobile.theme.LobbyRadius
import kotlinx.collections.immutable.ImmutableList
import kotlinx.collections.immutable.ImmutableMap
import kotlinx.collections.immutable.persistentListOf
import kotlinx.collections.immutable.toImmutableList
import uniffi.lobby_ffi.MobileEmote
import uniffi.lobby_ffi.MobileMessage
import kotlin.math.roundToInt

internal const val GROUP_WITHIN_MS = 5L * 60L * 1000L
internal const val GROUP_SPAN_MS = 10L * 60L * 1000L

internal sealed interface FeedItem {
    val key: String

    data class DayDivider(override val key: String, val label: String) : FeedItem
    data class MessageItem(
        override val key: String,
        val msg: MobileMessage,
        val isMe: Boolean,
        val firstInGroup: Boolean,
        val lastInGroup: Boolean,
        val afterDivider: Boolean = false,
    ) : FeedItem
}

internal fun buildFeedItems(messages: List<MobileMessage>, meId: String?): ImmutableList<FeedItem> {
    if (messages.isEmpty()) return persistentListOf()
    val out = ArrayList<FeedItem>(messages.size + 4)
    var lastDay: String? = null
    var groupAuthor: String? = null
    var groupStartMs = 0L
    var prevMs = 0L

    for (i in messages.indices) {
        val m = messages[i]
        val day = m.dayLabel
        val dayChanged = day != null && day != lastDay
        if (dayChanged) {
            out.add(FeedItem.DayDivider("day_${day}_$i", day))
            lastDay = day
        }

        val sameGroup = !dayChanged &&
            groupAuthor == m.authorId &&
            (m.createdAtMs - prevMs) in 0..GROUP_WITHIN_MS &&
            (m.createdAtMs - groupStartMs) in 0..GROUP_SPAN_MS

        val firstInGroup = !sameGroup
        if (firstInGroup) {
            groupAuthor = m.authorId
            groupStartMs = m.createdAtMs
        }
        prevMs = m.createdAtMs

        val next = messages.getOrNull(i + 1)
        val nextContinues = next != null &&
            (next.dayLabel == null || next.dayLabel == lastDay) &&
            next.authorId == m.authorId &&
            (next.createdAtMs - m.createdAtMs) in 0..GROUP_WITHIN_MS &&
            (next.createdAtMs - groupStartMs) in 0..GROUP_SPAN_MS

        out.add(
            FeedItem.MessageItem(
                key = m.id,
                msg = m,
                isMe = m.authorId == meId,
                firstInGroup = firstInGroup,
                lastInGroup = !nextContinues,
                afterDivider = dayChanged,
            ),
        )
    }
    return out.toImmutableList()
}

internal sealed interface BodyBlock {
    data class TextBlock(val text: String) : BodyBlock
    data class QuoteBlock(val text: String) : BodyBlock
    data class CodeBlock(val lang: String?, val code: String) : BodyBlock
}

private val FENCE_REGEX = Regex("```([a-zA-Z0-9_+-]*)\\r?\\n([\\s\\S]*?)```")
internal val EMOTE_TOKEN_REGEX = Regex(":([A-Za-z0-9_+-]+):")
private val INLINE_TOKEN_REGEX = Regex(
    "(https?://[^\\s<>()]+|`[^`\\n]+`|\\*\\*[^*\\n]+\\*\\*|~~[^~\\n]+~~|(?<!\\*)\\*[^*\\n]+\\*(?!\\*)|:([A-Za-z0-9_+-]+):|@[A-Za-z0-9_-]+)",
)

internal fun emoteBoxWidth(width: Int, height: Int, targetH: Float): Float {
    val w = width.toFloat().coerceAtLeast(1f)
    val h = height.toFloat().coerceAtLeast(1f)
    return (targetH * (w / h)).coerceIn(targetH * 0.5f, targetH * 3.0f).roundToInt().toFloat()
}

internal fun emoteBoxWidth(emote: MobileEmote, targetH: Float): Float =
    emoteBoxWidth(emote.width.toInt(), emote.height.toInt(), targetH)

internal fun extractEmoteOnlyRun(
    content: String,
    emoteMap: Map<String, MobileEmote>,
): List<MobileEmote>? {
    if (emoteMap.isEmpty()) return null
    val trimmed = content.trim()
    if (trimmed.isEmpty()) return null
    val emotes = ArrayList<MobileEmote>(4)
    var cursor = 0
    for (m in EMOTE_TOKEN_REGEX.findAll(trimmed)) {
        if (m.range.first > cursor && trimmed.substring(cursor, m.range.first).isNotBlank()) {
            return null
        }
        val emote = emoteMap[m.groupValues[1].lowercase()] ?: return null
        emotes.add(emote)
        if (emotes.size > 12) return null
        cursor = m.range.last + 1
    }
    if (emotes.isEmpty() || (cursor < trimmed.length && trimmed.substring(cursor).isNotBlank())) {
        return null
    }
    return emotes
}

internal fun splitBodyBlocks(content: String): List<BodyBlock> {
    val blocks = mutableListOf<BodyBlock>()
    var cursor = 0
    for (match in FENCE_REGEX.findAll(content)) {
        if (match.range.first > cursor) {
            appendTextAndQuotes(content.substring(cursor, match.range.first), blocks)
        }
        val lang = match.groupValues[1].trim().ifEmpty { null }
        val code = match.groupValues[2].trimEnd('\n', '\r')
        blocks.add(BodyBlock.CodeBlock(lang, code))
        cursor = match.range.last + 1
    }
    if (cursor < content.length) {
        appendTextAndQuotes(content.substring(cursor), blocks)
    }
    if (blocks.isEmpty()) blocks.add(BodyBlock.TextBlock(content))
    return blocks
}

private fun appendTextAndQuotes(segment: String, out: MutableList<BodyBlock>) {
    val trimmed = segment.trim('\n', '\r')
    if (trimmed.isEmpty()) return
    val lines = trimmed.lines()
    val buf = StringBuilder()
    var inQuote = false

    fun flush() {
        if (buf.isEmpty()) return
        val text = buf.toString()
        buf.clear()
        if (inQuote) out.add(BodyBlock.QuoteBlock(text)) else out.add(BodyBlock.TextBlock(text))
    }

    for (line in lines) {
        val quoteMatch = line.startsWith("> ") || line == ">"
        if (quoteMatch != inQuote && buf.isNotEmpty()) {
            flush()
        }
        inQuote = quoteMatch
        if (buf.isNotEmpty()) buf.append('\n')
        if (quoteMatch) {
            buf.append(line.removePrefix("> ").removePrefix(">"))
        } else {
            buf.append(line)
        }
    }
    flush()
}

@Composable
internal fun EmoteImage(
    sevenTvId: String,
    name: String,
    width: Int,
    height: Int,
    targetHeight: Dp,
    modifier: Modifier = Modifier,
) {
    val imageLoader = LocalLobbyImageLoader.current ?: return
    val widthDp = emoteBoxWidth(width, height, targetHeight.value).dp
    AsyncImage(
        model = LobbyEmoteRequest(sevenTvId),
        imageLoader = imageLoader,
        contentDescription = ":$name:",
        contentScale = ContentScale.Fit,
        modifier = modifier.size(width = widthDp, height = targetHeight),
    )
}

@Composable
internal fun EmoteImage(
    emote: MobileEmote,
    height: Dp,
    modifier: Modifier = Modifier,
) {
    EmoteImage(
        sevenTvId = emote.sevenTvId,
        name = emote.name,
        width = emote.width.toInt(),
        height = emote.height.toInt(),
        targetHeight = height,
        modifier = modifier,
    )
}

private const val META_RESERVE_ID = "__meta_reserve__"

internal fun canInlineMessageMeta(
    content: String,
    emoteMap: Map<String, MobileEmote>,
    hasImageLoader: Boolean,
    hasAttachments: Boolean,
): Boolean {
    if (hasAttachments || content.isEmpty()) return false
    if (hasImageLoader && extractEmoteOnlyRun(content, emoteMap) != null) return false
    return splitBodyBlocks(content).lastOrNull() is BodyBlock.TextBlock
}

@Composable
internal fun rememberMetaReserveWidth(
    edited: Boolean,
    timeLabel: String,
    leadingGap: Dp = 10.dp,
): Dp {
    val textMeasurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val metaStyle = MaterialTheme.typography.labelSmall
    val editedStyle = remember(metaStyle) { metaStyle.copy(fontStyle = FontStyle.Italic) }
    return remember(edited, timeLabel, leadingGap, density, metaStyle, editedStyle) {
        val timePx = textMeasurer.measure(text = timeLabel, style = metaStyle).size.width
        val editedPx = if (edited) {
            textMeasurer.measure(text = "edited", style = editedStyle).size.width +
                with(density) { 5.dp.roundToPx() }
        } else {
            0
        }
        with(density) { (timePx + editedPx).toDp() + leadingGap }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun FormattedMessageBody(
    content: String,
    isMe: Boolean,
    emoteMap: ImmutableMap<String, MobileEmote>,
    memberNamesLower: Set<String> = emptySet(),
    textAlpha: Float = 1f,
    inlineMetaReserveWidth: Dp? = null,
) {
    val imageLoader = LocalLobbyImageLoader.current
    val emoteOnly = remember(content, emoteMap) { extractEmoteOnlyRun(content, emoteMap) }
    if (emoteOnly != null && imageLoader != null) {
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            emoteOnly.forEach { emote ->
                EmoteImage(emote = emote, height = 46.dp)
            }
        }
        return
    }

    val blocks = remember(content) { splitBodyBlocks(content) }
    val linkColor = if (isMe) Color(0xFFE3D8FF) else LobbyColors.Accent
    val inlineCodeBg = if (isMe) Color(0x2E000000) else LobbyColors.EditorBg
    val mentionBg = if (isMe) LobbyColors.OwnMentionChipBg else LobbyColors.MentionChipBg
    val mentionFg = if (isMe) LobbyColors.Foreground else LobbyColors.Accent

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        blocks.forEachIndexed { blockIndex, block ->
            val reserveForBlock = if (blockIndex == blocks.lastIndex) inlineMetaReserveWidth else null
            when (block) {
                is BodyBlock.CodeBlock -> {
                    Surface(
                        color = LobbyColors.EditorBg,
                        shape = RoundedCornerShape(LobbyRadius.Control),
                        border = BorderStroke(1.dp, LobbyColors.Border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            if (block.lang != null) {
                                Text(
                                    text = block.lang,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = LobbyColors.MutedForeground,
                                )
                            }
                            Text(
                                text = block.code,
                                fontFamily = FontFamily.Monospace,
                                fontSize = 13.5.sp,
                                lineHeight = 19.sp,
                                color = LobbyColors.Foreground,
                                modifier = Modifier.horizontalScroll(rememberScrollState()),
                            )
                        }
                    }
                }

                is BodyBlock.QuoteBlock -> {
                    val (annotated, inlineContent) = rememberInlineContent(
                        text = block.text,
                        isMe = isMe,
                        emoteMap = emoteMap,
                        memberNamesLower = memberNamesLower,
                        hasImageLoader = imageLoader != null,
                        linkColor = linkColor,
                        inlineCodeBg = inlineCodeBg,
                        mentionBg = mentionBg,
                        mentionFg = mentionFg,
                    )
                    Row(
                        modifier = Modifier.padding(vertical = 2.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .width(3.dp)
                                .height(20.dp)
                                .clip(CircleShape)
                                .background(if (isMe) LobbyColors.ChromeSecondary else LobbyColors.Accent),
                        )
                        Text(
                            text = annotated,
                            inlineContent = inlineContent,
                            style = MaterialTheme.typography.bodyMedium,
                            color = LobbyColors.ChromeSecondary.copy(alpha = textAlpha),
                        )
                    }
                }

                is BodyBlock.TextBlock -> {
                    val (annotated, inlineContent) = rememberInlineContent(
                        text = block.text,
                        isMe = isMe,
                        emoteMap = emoteMap,
                        memberNamesLower = memberNamesLower,
                        hasImageLoader = imageLoader != null,
                        linkColor = linkColor,
                        inlineCodeBg = inlineCodeBg,
                        mentionBg = mentionBg,
                        mentionFg = mentionFg,
                        metaReserveWidth = reserveForBlock,
                    )
                    Text(
                        text = annotated,
                        inlineContent = inlineContent,
                        style = MaterialTheme.typography.bodyLarge,
                        color = LobbyColors.Foreground.copy(alpha = textAlpha),
                    )
                }
            }
        }
    }
}

@Composable
private fun rememberInlineContent(
    text: String,
    isMe: Boolean,
    emoteMap: ImmutableMap<String, MobileEmote>,
    memberNamesLower: Set<String>,
    hasImageLoader: Boolean,
    linkColor: Color,
    inlineCodeBg: Color,
    mentionBg: Color,
    mentionFg: Color,
    metaReserveWidth: Dp? = null,
): Pair<AnnotatedString, Map<String, InlineTextContent>> {
    val textMeasurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val chipTextStyle = MaterialTheme.typography.bodyLarge.copy(
        fontWeight = FontWeight.SemiBold,
        lineHeight = 20.sp,
    )
    return remember(
        text,
        isMe,
        emoteMap,
        memberNamesLower,
        hasImageLoader,
        density,
        chipTextStyle,
        metaReserveWidth,
    ) {
        val inlineMap = mutableMapOf<String, InlineTextContent>()
        val str = buildAnnotatedString {
            var idx = 0
            for (m in INLINE_TOKEN_REGEX.findAll(text)) {
                val tok = m.value
                val emoteName = m.groupValues.getOrNull(2).orEmpty()
                if (emoteName.isNotEmpty()) {
                    val emote = emoteMap[emoteName.lowercase()]
                    if (emote == null || !hasImageLoader) continue
                    if (m.range.first > idx) append(text.substring(idx, m.range.first))
                    val id = "emote_${emote.sevenTvId}"
                    if (!inlineMap.containsKey(id)) {
                        val w = emoteBoxWidth(emote, 26f)
                        inlineMap[id] = InlineTextContent(
                            Placeholder(
                                width = w.sp,
                                height = 26.sp,
                                placeholderVerticalAlign = PlaceholderVerticalAlign.Center,
                            ),
                        ) {
                            EmoteImage(emote = emote, height = 26.dp)
                        }
                    }
                    appendInlineContent(id, tok)
                    idx = m.range.last + 1
                    continue
                }

                if (tok.startsWith("@")) {
                    val prev = if (m.range.first > 0) text[m.range.first - 1] else null
                    val validStart = prev == null || !(prev.isLetterOrDigit() || prev == '_' || prev == '-')
                    if (!validStart) continue
                    val handle = tok.substring(1).lowercase()
                    val knownMention = handle == "everyone" || handle in memberNamesLower
                    if (!knownMention) continue
                    if (m.range.first > idx) append(text.substring(idx, m.range.first))
                    val id = "mention_${tok.lowercase()}"
                    if (!inlineMap.containsKey(id)) {
                        val measured = textMeasurer.measure(text = tok, style = chipTextStyle)
                        val chipWidthSp = with(density) {
                            (measured.size.width.toDp() + 12.dp).toSp()
                        }
                        inlineMap[id] = InlineTextContent(
                            Placeholder(
                                width = chipWidthSp,
                                height = 22.sp,
                                placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
                            ),
                        ) {
                            Box(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .clip(RoundedCornerShape(6.dp))
                                    .background(mentionBg),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    text = tok,
                                    style = chipTextStyle,
                                    color = mentionFg,
                                    maxLines = 1,
                                    softWrap = false,
                                )
                            }
                        }
                    }
                    appendInlineContent(id, tok)
                    idx = m.range.last + 1
                    continue
                }

                if (m.range.first > idx) append(text.substring(idx, m.range.first))
                when {
                    tok.startsWith("`") && tok.endsWith("`") && tok.length >= 2 -> {
                        withStyle(
                            SpanStyle(
                                fontFamily = FontFamily.Monospace,
                                fontSize = 14.5.sp,
                                background = inlineCodeBg,
                                color = LobbyColors.Foreground,
                            ),
                        ) {
                            append(" ${tok.substring(1, tok.length - 1)} ")
                        }
                    }

                    tok.startsWith("**") && tok.endsWith("**") && tok.length > 4 -> {
                        withStyle(SpanStyle(fontWeight = FontWeight.Bold)) {
                            append(tok.substring(2, tok.length - 2))
                        }
                    }

                    tok.startsWith("~~") && tok.endsWith("~~") && tok.length > 4 -> {
                        withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) {
                            append(tok.substring(2, tok.length - 2))
                        }
                    }

                    tok.startsWith("*") && tok.endsWith("*") && tok.length > 2 -> {
                        withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                            append(tok.substring(1, tok.length - 1))
                        }
                    }

                    else -> {
                        withLink(
                            LinkAnnotation.Url(
                                url = tok,
                                styles = TextLinkStyles(
                                    style = SpanStyle(
                                        color = linkColor,
                                        textDecoration = TextDecoration.Underline,
                                    ),
                                ),
                                linkInteractionListener = { openExternalUrl(tok) },
                            ),
                        ) {
                            append(tok)
                        }
                    }
                }
                idx = m.range.last + 1
            }
            if (idx < text.length) append(text.substring(idx))
            if (metaReserveWidth != null && metaReserveWidth > 0.dp) {
                val reserveWidthSp = with(density) { metaReserveWidth.toSp() }
                inlineMap[META_RESERVE_ID] = InlineTextContent(
                    Placeholder(
                        width = reserveWidthSp,
                        height = 16.sp,
                        placeholderVerticalAlign = PlaceholderVerticalAlign.TextBottom,
                    ),
                ) {
                    Box(Modifier.fillMaxSize())
                }
                append("\u200B")
                appendInlineContent(META_RESERVE_ID)
            }
        }
        str to inlineMap
    }
}

internal fun formatByteSize(bytes: Long): String {
    if (bytes < 1024L) return "$bytes B"
    val kb = bytes / 1024.0
    if (kb < 1024.0) return "${(kb * 10).roundToInt() / 10.0} KB"
    val mb = kb / 1024.0
    if (mb < 1024.0) return "${(mb * 10).roundToInt() / 10.0} MB"
    val gb = mb / 1024.0
    return "${(gb * 10).roundToInt() / 10.0} GB"
}
