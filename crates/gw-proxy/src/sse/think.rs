const MAX_THINK_HOLDBACK_BYTES: usize = 18;

const THINK_TAGS: [(&str, &str); 3] = [
    ("<think>", "</think>"),
    ("<thinking>", "</thinking>"),
    ("<budget:thinking>", "</budget:thinking>"),
];

#[derive(Debug, Clone)]
pub(super) enum ThinkState {
    OutsideTag {
        buf: String,
    },
    InsideThink {
        close_tag: &'static str,
        holdback: String,
    },
    PassedBody,
}

impl Default for ThinkState {
    fn default() -> Self {
        Self::OutsideTag { buf: String::new() }
    }
}

impl ThinkState {
    /// Splits incoming `delta.content` into `(emitted_reasoning, emitted_content)`.
    pub(super) fn push(&mut self, input: &str) -> (String, String) {
        let mut out_reasoning = String::new();
        let mut out_content = String::new();

        match self {
            Self::PassedBody => {
                out_content.push_str(input);
            }
            Self::OutsideTag { buf } => {
                buf.push_str(input);
                let trimmed = buf.trim_start();
                if trimmed.is_empty() {
                    if buf.len() > MAX_THINK_HOLDBACK_BYTES {
                        let flushed = std::mem::take(buf);
                        *self = Self::PassedBody;
                        out_content.push_str(&flushed);
                    }
                    return (out_reasoning, out_content);
                }

                if !trimmed.starts_with('<') {
                    let flushed = std::mem::take(buf);
                    *self = Self::PassedBody;
                    out_content.push_str(&flushed);
                    return (out_reasoning, out_content);
                }

                let mut matched_open: Option<(&'static str, String)> = None;
                let mut is_prefix = false;
                for (open, close) in THINK_TAGS {
                    if let Some(after) = trimmed.strip_prefix(open) {
                        matched_open = Some((close, after.to_string()));
                        break;
                    }
                    if open.starts_with(trimmed) {
                        is_prefix = true;
                    }
                }

                if let Some((close_tag, after)) = matched_open {
                    *self = Self::InsideThink {
                        close_tag,
                        holdback: String::new(),
                    };
                    if !after.is_empty() {
                        let OwnedAfter(next) = OwnedAfter(after);
                        let (r, c) = self.push(&next);
                        out_reasoning.push_str(&r);
                        out_content.push_str(&c);
                    }
                    return (out_reasoning, out_content);
                }

                if is_prefix && trimmed.len() <= MAX_THINK_HOLDBACK_BYTES {
                    if buf.len() != trimmed.len() {
                        *buf = trimmed.to_string();
                    }
                    return (out_reasoning, out_content);
                }

                let flushed = std::mem::take(buf);
                *self = Self::PassedBody;
                out_content.push_str(&flushed);
            }
            Self::InsideThink {
                close_tag,
                holdback,
            } => {
                holdback.push_str(input);
                if let Some(close_idx) = holdback.find(*close_tag) {
                    out_reasoning.push_str(&holdback[..close_idx]);
                    let after = holdback[close_idx + close_tag.len()..].to_string();
                    *self = Self::PassedBody;
                    out_content.push_str(&after);
                    return (out_reasoning, out_content);
                }

                let safe_split = compute_holdback_split(holdback, close_tag);
                if safe_split > 0 {
                    out_reasoning.push_str(&holdback[..safe_split]);
                    holdback.drain(..safe_split);
                }
            }
        }

        (out_reasoning, out_content)
    }

    pub(super) fn flush(&mut self) -> (String, String) {
        match std::mem::replace(self, Self::PassedBody) {
            Self::OutsideTag { buf } => (String::new(), buf),
            Self::InsideThink { holdback, .. } => (holdback, String::new()),
            Self::PassedBody => (String::new(), String::new()),
        }
    }
}

struct OwnedAfter(String);

fn compute_holdback_split(buf: &str, close_tag: &str) -> usize {
    let max_suffix = close_tag.len().saturating_sub(1).min(buf.len());
    let mut best_hold = 0usize;
    let start_search = buf.len().saturating_sub(max_suffix);
    for (idx, _) in buf.char_indices() {
        if idx < start_search {
            continue;
        }
        let suffix = &buf[idx..];
        if close_tag.starts_with(suffix) {
            best_hold = suffix.len();
            break;
        }
    }
    let mut split = buf.len().saturating_sub(best_hold);
    while split > 0 && !buf.is_char_boundary(split) {
        split -= 1;
    }
    split
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_think_state_machine_handles_split_tags_and_eof_flush() {
        let mut sm = ThinkState::default();
        let (r1, c1) = sm.push("<thi");
        assert_eq!((r1.as_str(), c1.as_str()), ("", ""));
        let (r2, c2) = sm.push("nk>step 1");
        assert_eq!((r2.as_str(), c2.as_str()), ("step 1", ""));
        let (r3, c3) = sm.push("</thi");
        assert_eq!((r3.as_str(), c3.as_str()), ("", ""));
        let (r4, c4) = sm.push("nk>answer");
        assert_eq!((r4.as_str(), c4.as_str()), ("", "answer"));
        let (r5, c5) = sm.flush();
        assert_eq!((r5.as_str(), c5.as_str()), ("", ""));

        // Partial `<t` at EOF without closing tag flushes losslessly
        let mut eof_sm = ThinkState::default();
        let (er1, ec1) = eof_sm.push("<t");
        assert_eq!((er1.as_str(), ec1.as_str()), ("", ""));
        let (er2, ec2) = eof_sm.flush();
        assert_eq!((er2.as_str(), ec2.as_str()), ("", "<t"));
    }
}
