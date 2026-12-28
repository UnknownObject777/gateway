/// Hard cap (`1 MiB`) on a single SSE line or accumulated event block before a delimiter.
pub(crate) const MAX_SSE_FRAME_BYTES: usize = 1_048_576;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SseSplitError {
    FrameSizeLimitExceeded,
    InvalidUtf8,
}

/// Strict WHATWG SSE line splitter (`\r\n`, `\r`, `\n` only) with byte-0 UTF-8 BOM stripping
/// and a hard `MAX_SSE_FRAME_BYTES` (`1 MiB`) memory bound.
#[derive(Debug)]
pub(crate) struct SseLineSplitter {
    bom_resolved: bool,
    bom_buf: Vec<u8>,
    after_cr: bool,
    line_buf: Vec<u8>,
    event_bytes: usize,
    max_bytes: usize,
}

impl SseLineSplitter {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            bom_resolved: false,
            bom_buf: Vec::with_capacity(3),
            after_cr: false,
            line_buf: Vec::new(),
            event_bytes: 0,
            max_bytes,
        }
    }

    pub fn push_bytes(&mut self, chunk: &[u8]) -> Result<Vec<String>, SseSplitError> {
        let mut slice = chunk;
        let mut leftover_bom: Option<Vec<u8>> = None;

        if !self.bom_resolved {
            let needed = 3 - self.bom_buf.len();
            let take = slice.len().min(needed);
            self.bom_buf.extend_from_slice(&slice[..take]);
            slice = &slice[take..];

            if self.bom_buf.len() == 3 {
                self.bom_resolved = true;
                if self.bom_buf == [0xEF, 0xBB, 0xBF] {
                    self.bom_buf.clear();
                } else {
                    leftover_bom = Some(std::mem::take(&mut self.bom_buf));
                }
            } else if !self.bom_buf.is_empty() && ![0xEF, 0xBB, 0xBF].starts_with(&self.bom_buf) {
                self.bom_resolved = true;
                leftover_bom = Some(std::mem::take(&mut self.bom_buf));
            } else {
                return Ok(Vec::new());
            }
        }

        let mut lines = Vec::new();
        if let Some(prefix) = leftover_bom {
            self.process_slice(&prefix, &mut lines)?;
        }
        self.process_slice(slice, &mut lines)?;
        Ok(lines)
    }

    fn process_slice(
        &mut self,
        slice: &[u8],
        lines: &mut Vec<String>,
    ) -> Result<(), SseSplitError> {
        for &b in slice {
            if self.after_cr {
                self.after_cr = false;
                if b == b'\n' {
                    continue;
                }
            }

            match b {
                b'\r' => {
                    self.after_cr = true;
                    let line = self.take_line()?;
                    if line.is_empty() {
                        self.event_bytes = 0;
                    }
                    lines.push(line);
                }
                b'\n' => {
                    let line = self.take_line()?;
                    if line.is_empty() {
                        self.event_bytes = 0;
                    }
                    lines.push(line);
                }
                other => {
                    if self.line_buf.len() + 1 > self.max_bytes
                        || self.event_bytes + 1 > self.max_bytes
                    {
                        return Err(SseSplitError::FrameSizeLimitExceeded);
                    }
                    self.line_buf.push(other);
                    self.event_bytes += 1;
                }
            }
        }
        Ok(())
    }

    fn take_line(&mut self) -> Result<String, SseSplitError> {
        let bytes = std::mem::take(&mut self.line_buf);
        String::from_utf8(bytes).map_err(|_| SseSplitError::InvalidUtf8)
    }

    pub fn finish(&mut self) -> Result<Option<String>, SseSplitError> {
        if !self.bom_resolved && !self.bom_buf.is_empty() {
            self.bom_resolved = true;
            let prefix = std::mem::take(&mut self.bom_buf);
            let mut lines = Vec::new();
            self.process_slice(&prefix, &mut lines)?;
        }
        if self.line_buf.is_empty() {
            Ok(None)
        } else {
            self.take_line().map(Some)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatwg_sse_splitter_handles_bom_split_crlf_unicode_separators_and_1mib_cap() {
        let mut splitter = SseLineSplitter::new(MAX_SSE_FRAME_BYTES);
        // Split UTF-8 BOM across chunks + \r\n split across chunks + U+2028 inside JSON
        let c1 = b"\xEF\xBB";
        let c2 = b"\xBFdata: {\"text\":\"a\xE2\x80\xA8b\"}\r";
        let c3 = b"\n\rdata: [DONE]\n\n";

        assert_eq!(splitter.push_bytes(c1).expect("c1"), Vec::<String>::new());
        let l2 = splitter.push_bytes(c2).expect("c2");
        assert_eq!(l2, vec!["data: {\"text\":\"a\u{2028}b\"}"]);
        let l3 = splitter.push_bytes(c3).expect("c3");
        assert_eq!(l3, vec!["", "data: [DONE]", ""]);

        // 1 MiB cap enforcement
        let mut capped = SseLineSplitter::new(64);
        let err = capped
            .push_bytes(&[b'x'; 65])
            .expect_err("exceeds 64 bytes");
        assert_eq!(err, SseSplitError::FrameSizeLimitExceeded);
    }
}
