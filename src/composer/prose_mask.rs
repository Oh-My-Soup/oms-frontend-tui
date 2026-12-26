//! Pure-Rust Markdown and HTML/XML non-prose masking preserving exact UTF-8 byte offsets.
//!
//! Masks fenced code blocks, inline backtick code spans, and HTML/XML tags/sections with
//! ASCII spaces (preserving newlines) so magic-keyword detection, spelling checks, and
//! ghost word completion operate exclusively on user prose.

/// Produce a byte-length-preserving copy of `text` where non-prose regions (fenced code blocks,
/// inline backtick spans, and HTML/XML tags/sections) are replaced by ASCII spaces.
///
/// Every byte offset in the returned string corresponds 1:1 with the same byte offset in `text`
/// for unmasked prose regions.
pub(crate) fn mask_non_prose(text: &str) -> String {
    if !text.contains('`') && !text.contains('<') && !text.contains("~~~") {
        return text.to_owned();
    }

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut masked = vec![false; len];

    // Step 1: mask fenced code blocks line by line.
    let mut fence_char: Option<u8> = None;
    let mut fence_len = 0usize;
    let mut line_start = 0usize;
    while line_start <= len {
        let line_end = bytes
            .get(line_start..)
            .and_then(|tail| tail.iter().position(|&byte| byte == b'\n'))
            .map_or(len, |rel| line_start.saturating_add(rel));
        let line = text.get(line_start..line_end).unwrap_or("");

        if let Some(active_char) = fence_char {
            mark_range(&mut masked, line_start, line_end);
            if closes_fence(line, active_char, fence_len) {
                fence_char = None;
                fence_len = 0;
            }
        } else if let Some((open_char, open_len)) = opening_fence(line) {
            fence_char = Some(open_char);
            fence_len = open_len;
            mark_range(&mut masked, line_start, line_end);
        }

        if line_end == len {
            break;
        }
        line_start = line_end.saturating_add(1);
    }

    // Step 2: mask inline backtick code spans and HTML/XML tags over unmasked ranges.
    let mut pos = 0usize;
    while pos < len {
        if masked.get(pos).copied().unwrap_or(false) {
            pos = pos.saturating_add(1);
            continue;
        }
        let byte = bytes.get(pos).copied().unwrap_or(0);
        if byte == b'`' {
            let run_end = backtick_run_end(bytes, pos);
            let run_len = run_end.saturating_sub(pos);
            if let Some(close_end) = find_backtick_close(bytes, run_end, run_len, &masked) {
                mark_range(&mut masked, pos, close_end);
                pos = close_end;
            } else {
                pos = run_end;
            }
            continue;
        }
        if byte == b'<' {
            let tag_end = mask_tag_at(bytes, pos, &mut masked);
            pos = if tag_end > pos {
                tag_end
            } else {
                pos.saturating_add(1)
            };
            continue;
        }
        pos = pos.saturating_add(1);
    }

    let mut out = Vec::with_capacity(len);
    for (idx, &byte) in bytes.iter().enumerate() {
        let is_masked = masked.get(idx).copied().unwrap_or(false);
        if is_masked && byte != b'\n' {
            out.push(b' ');
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

fn mark_range(masked: &mut [bool], start: usize, end: usize) {
    if let Some(slice) = masked.get_mut(start..end) {
        slice.fill(true);
    }
}

fn opening_fence(line: &str) -> Option<(u8, usize)> {
    let trimmed = strip_up_to_three_spaces(line);
    let first = trimmed.as_bytes().first().copied()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed
        .as_bytes()
        .iter()
        .take_while(|&&byte| byte == first)
        .count();
    if count < 3 {
        return None;
    }
    // CommonMark: backtick fence info string cannot contain backticks.
    if first == b'`' && trimmed.get(count..).is_some_and(|info| info.contains('`')) {
        return None;
    }
    Some((first, count))
}

fn closes_fence(line: &str, fence_char: u8, min_len: usize) -> bool {
    let trimmed = strip_up_to_three_spaces(line);
    let count = trimmed
        .as_bytes()
        .iter()
        .take_while(|&&byte| byte == fence_char)
        .count();
    if count < min_len {
        return false;
    }
    trimmed
        .get(count..)
        .is_some_and(|rest| rest.trim().is_empty())
}

fn strip_up_to_three_spaces(line: &str) -> &str {
    let spaces = line
        .as_bytes()
        .iter()
        .take(3)
        .take_while(|&&byte| byte == b' ')
        .count();
    line.get(spaces..).unwrap_or("")
}

fn backtick_run_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while bytes.get(end).copied() == Some(b'`') {
        end = end.saturating_add(1);
    }
    end
}

fn find_backtick_close(
    bytes: &[u8],
    from: usize,
    run_len: usize,
    masked: &[bool],
) -> Option<usize> {
    let mut pos = from;
    while pos < bytes.len() {
        if masked.get(pos).copied().unwrap_or(false) {
            pos = pos.saturating_add(1);
            continue;
        }
        if bytes.get(pos).copied() == Some(b'`') {
            let end = backtick_run_end(bytes, pos);
            if end.saturating_sub(pos) == run_len {
                return Some(end);
            }
            pos = end;
            continue;
        }
        pos = pos.saturating_add(1);
    }
    None
}

fn mask_tag_at(bytes: &[u8], start: usize, masked: &mut [bool]) -> usize {
    if bytes.get(start..start.saturating_add(4)) == Some(b"<!--") {
        let stop = bytes
            .get(start.saturating_add(4)..)
            .and_then(|tail| tail.windows(3).position(|win| win == b"-->"))
            .map_or(bytes.len(), |rel| start.saturating_add(4 + rel + 3));
        mark_range(masked, start, stop);
        return stop;
    }

    let mut pos = start.saturating_add(1);
    let mut is_closing = false;
    if bytes.get(pos).copied() == Some(b'/') {
        is_closing = true;
        pos = pos.saturating_add(1);
    }
    let Some(name_end) = read_tag_name_end(bytes, pos) else {
        return start;
    };
    let Some(gt_pos) = find_tag_end(bytes, name_end) else {
        return start;
    };
    let tag_end = gt_pos.saturating_add(1);
    let self_closing = gt_pos > start && bytes.get(gt_pos.saturating_sub(1)).copied() == Some(b'/');
    mark_range(masked, start, tag_end);
    if is_closing || self_closing {
        return tag_end;
    }

    let tag_name = bytes.get(pos..name_end).unwrap_or(&[]);
    if let Some(close_end) = find_matching_close(bytes, tag_end, tag_name, masked) {
        mark_range(masked, tag_end, close_end);
        close_end
    } else {
        tag_end
    }
}

fn read_tag_name_end(bytes: &[u8], start: usize) -> Option<usize> {
    let first = bytes.get(start).copied()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut end = start.saturating_add(1);
    while let Some(&byte) = bytes.get(end) {
        if byte.is_ascii_alphanumeric() || byte == b'-' {
            end = end.saturating_add(1);
        } else {
            break;
        }
    }
    Some(end)
}

fn find_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    let mut pos = start;
    while let Some(&byte) = bytes.get(pos) {
        if let Some(active) = quote {
            if byte == active {
                quote = None;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
        } else if byte == b'>' {
            return Some(pos);
        } else if byte == b'<' {
            return None;
        }
        pos = pos.saturating_add(1);
    }
    None
}

fn find_matching_close(
    bytes: &[u8],
    start: usize,
    tag_name: &[u8],
    masked: &[bool],
) -> Option<usize> {
    let mut depth = 1usize;
    let mut pos = start;
    while pos < bytes.len() {
        if masked.get(pos).copied().unwrap_or(false) || bytes.get(pos).copied() != Some(b'<') {
            pos = pos.saturating_add(1);
            continue;
        }
        let mut cursor = pos.saturating_add(1);
        let mut is_close = false;
        if bytes.get(cursor).copied() == Some(b'/') {
            is_close = true;
            cursor = cursor.saturating_add(1);
        }
        let Some(name_end) = read_tag_name_end(bytes, cursor) else {
            pos = pos.saturating_add(1);
            continue;
        };
        let Some(gt_pos) = find_tag_end(bytes, name_end) else {
            pos = pos.saturating_add(1);
            continue;
        };
        let candidate = bytes.get(cursor..name_end).unwrap_or(&[]);
        if candidate.eq_ignore_ascii_case(tag_name) {
            let self_closing =
                gt_pos > pos && bytes.get(gt_pos.saturating_sub(1)).copied() == Some(b'/');
            if is_close {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(gt_pos.saturating_add(1));
                }
            } else if !self_closing {
                depth = depth.saturating_add(1);
            }
        }
        pos = gt_pos.saturating_add(1);
    }
    None
}
