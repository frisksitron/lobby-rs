//! Pure sans-IO incremental WHATWG Server-Sent Events (SSE) frame decoder.
//!
//! Shared between `lobby-client` and `lobby-conformance` so every workspace client parses SSE
//! identically with bounded memory and multi-byte UTF-8 safety across chunk boundaries.

/// One dispatched SSE event frame (terminated by a blank line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSseFrame {
    pub event: String,
    pub id: Option<String>,
    pub data: String,
}

/// One item emitted by [`SseDecoder::next_item`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseItem {
    Frame(RawSseFrame),
    /// Comment line (`:...`), e.g. keepalive — proves stream liveness without dispatching an event.
    Comment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("SSE event exceeded size limit")]
pub struct SseOversized;

/// Incremental byte-fed SSE parser with a strict per-buffer / per-event byte cap.
pub struct SseDecoder {
    max_bytes: usize,
    buf: Vec<u8>,
    event_name: Option<String>,
    id: Option<String>,
    data_lines: Vec<String>,
    data_bytes: usize,
}

impl SseDecoder {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            buf: Vec::with_capacity(4096),
            event_name: None,
            id: None,
            data_lines: Vec::new(),
            data_bytes: 0,
        }
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<(), SseOversized> {
        if self.buf.len().saturating_add(chunk.len()) > self.max_bytes {
            return Err(SseOversized);
        }
        self.buf.extend_from_slice(chunk);
        Ok(())
    }

    /// Pulls the next complete SSE frame or comment from buffered bytes.
    pub fn next_item(&mut self) -> Result<Option<SseItem>, SseOversized> {
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line_bytes = self.buf.drain(..=pos).collect::<Vec<u8>>();
            // Strip '\n' and optional preceding '\r'.
            line_bytes.pop();
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            if let Some(item) = self.feed_line(&line)? {
                return Ok(Some(item));
            }
        }
        Ok(None)
    }

    /// Per WHATWG SSE, an incomplete frame without a terminating blank line at EOF is discarded.
    pub fn finish_eof(&mut self) {
        self.buf.clear();
        self.event_name = None;
        self.id = None;
        self.data_lines.clear();
        self.data_bytes = 0;
    }

    fn feed_line(&mut self, line: &str) -> Result<Option<SseItem>, SseOversized> {
        if line.is_empty() {
            return Ok(self.dispatch_buffered().map(SseItem::Frame));
        }
        if line.starts_with(':') {
            return Ok(Some(SseItem::Comment));
        }
        let (field, raw_val) = match line.split_once(':') {
            Some((k, v)) => (k, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => {
                self.event_name = Some(raw_val.to_owned());
            }
            "id" if !raw_val.contains('\0') => {
                self.id = Some(raw_val.to_owned());
            }
            "data" => {
                self.data_bytes = self.data_bytes.saturating_add(raw_val.len() + 1);
                if self.data_bytes > self.max_bytes {
                    return Err(SseOversized);
                }
                self.data_lines.push(raw_val.to_owned());
            }
            _ => {}
        }
        Ok(None)
    }

    fn dispatch_buffered(&mut self) -> Option<RawSseFrame> {
        let event_name = self.event_name.take();
        let id = self.id.take();
        self.data_bytes = 0;
        if self.data_lines.is_empty() {
            return None;
        }
        let data = std::mem::take(&mut self.data_lines).join("\n");
        let event = event_name.unwrap_or_else(|| "message".to_owned());
        Some(RawSseFrame { event, id, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_crlf_lf_comments_split_utf8_and_discards_truncated_eof() {
        let mut dec = SseDecoder::new(4096);
        let wire =
            ": ping\r\nevent: chat\r\nid: lby:1\ndata: {\"t\":\"😀\"}\n\nevent: partial\ndata: {}";
        let bytes = wire.as_bytes();
        // Feed 3 bytes at a time so multi-byte UTF-8 and CRLF cross chunk boundaries.
        let mut items = Vec::new();
        for chunk in bytes.chunks(3) {
            dec.push(chunk).unwrap();
            while let Some(item) = dec.next_item().unwrap() {
                items.push(item);
            }
        }
        dec.finish_eof();
        assert_eq!(dec.next_item().unwrap(), None);
        assert_eq!(
            items,
            vec![
                SseItem::Comment,
                SseItem::Frame(RawSseFrame {
                    event: "chat".into(),
                    id: Some("lby:1".into()),
                    data: "{\"t\":\"😀\"}".into(),
                }),
            ]
        );
    }

    #[test]
    fn rejects_oversized_data() {
        let mut dec = SseDecoder::new(20);
        dec.push(b"data: 1234567890\n").unwrap();
        assert_eq!(dec.next_item(), Ok(None));
        dec.push(b"data: 1234567890\n").unwrap();
        assert_eq!(dec.next_item(), Err(SseOversized));

        let mut dec2 = SseDecoder::new(8);
        assert_eq!(dec2.push(b"012345678"), Err(SseOversized));
    }
}
