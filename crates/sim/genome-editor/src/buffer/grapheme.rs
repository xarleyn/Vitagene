//! UTF-8, code point, grapheme-cluster and word-boundary helpers.
//!
//! The editor core is dependency-free and integer-only, so this module
//! implements the subset of Unicode segmentation that text editing needs:
//! CRLF clusters, combining marks, variation selectors, emoji modifiers,
//! ZWJ emoji sequences, regional-indicator flag pairs and common Hangul
//! jamo/syllable composition. It is deterministic and works purely on UTF-8
//! byte offsets.
//!
//! This is not a full UAX #29 implementation (no external crate dependency is
//! allowed in the editor core). The covered cases are documented and tested;
//! unknown code points are treated as standalone clusters.

/// Floor `offset` to the previous valid UTF-8 code point boundary.
pub(crate) fn floor_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// Ceil `offset` to the next valid UTF-8 code point boundary.
pub(crate) fn ceil_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset < text.len() && !text.is_char_boundary(offset) {
        offset += 1;
    }
    offset
}

fn prev_char_boundary(text: &str, offset: usize) -> usize {
    let offset = floor_char_boundary(text, offset);
    if offset == 0 {
        return 0;
    }
    let mut boundary = offset - 1;
    while boundary > 0 && !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    boundary
}

fn char_at(text: &str, offset: usize) -> Option<char> {
    if offset >= text.len() || !text.is_char_boundary(offset) {
        return None;
    }
    text[offset..].chars().next()
}

fn is_variation_selector(ch: char) -> bool {
    matches!(ch as u32, 0xFE00..=0xFE0F | 0xE0100..=0xE01EF)
}

fn is_emoji_modifier(ch: char) -> bool {
    matches!(ch as u32, 0x1F3FB..=0x1F3FF)
}

fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0711
            | 0x0730..=0x074A
            | 0x07A6..=0x07B0
            | 0x07EB..=0x07F3
            | 0x0816..=0x0819
            | 0x081B..=0x0823
            | 0x0825..=0x0827
            | 0x0829..=0x082D
            | 0x0859..=0x085B
            | 0x08D3..=0x08E1
            | 0x08E3..=0x0902
            | 0x093A
            | 0x093C
            | 0x0941..=0x0948
            | 0x094D
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            | 0x0981
            | 0x09BC
            | 0x09C1..=0x09C4
            | 0x09CD
            | 0x09E2..=0x09E3
            | 0x0A01..=0x0A02
            | 0x0A3C
            | 0x0A41..=0x0A42
            | 0x0A47..=0x0A48
            | 0x0A4B..=0x0A4D
            | 0x0A51
            | 0x0A70..=0x0A71
            | 0x0A75
            | 0x0A81..=0x0A82
            | 0x0ABC
            | 0x0AC1..=0x0AC5
            | 0x0AC7..=0x0AC8
            | 0x0ACD
            | 0x0AE2..=0x0AE3
            | 0x0B01
            | 0x0B3C
            | 0x0B3F
            | 0x0B41..=0x0B44
            | 0x0B4D
            | 0x0B56
            | 0x0B62..=0x0B63
            | 0x0B82
            | 0x0BC0
            | 0x0BCD
            | 0x0C00
            | 0x0C04
            | 0x0C3E..=0x0C40
            | 0x0C46..=0x0C48
            | 0x0C4A..=0x0C4D
            | 0x0C55..=0x0C56
            | 0x0C62..=0x0C63
            | 0x0C81
            | 0x0CBC
            | 0x0CBF
            | 0x0CC6
            | 0x0CCC..=0x0CCD
            | 0x0CE2..=0x0CE3
            | 0x0D00..=0x0D01
            | 0x0D3B..=0x0D3C
            | 0x0D41..=0x0D44
            | 0x0D4D
            | 0x0D62..=0x0D63
            | 0x0D81
            | 0x0DCA
            | 0x0DD2..=0x0DD4
            | 0x0DD6
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x0EB1
            | 0x0EB4..=0x0EBC
            | 0x0EC8..=0x0ECD
            | 0x0F18..=0x0F19
            | 0x0F35
            | 0x0F37
            | 0x0F39
            | 0x0F71..=0x0F7E
            | 0x0F80..=0x0F84
            | 0x0F86..=0x0F87
            | 0x0F8D..=0x0F97
            | 0x0F99..=0x0FBC
            | 0x0FC6
            | 0x102D..=0x1030
            | 0x1032..=0x1037
            | 0x1039..=0x103A
            | 0x103D..=0x103E
            | 0x1058..=0x1059
            | 0x105E..=0x1060
            | 0x1071..=0x1074
            | 0x1082
            | 0x1085..=0x1086
            | 0x108D
            | 0x109D
            | 0x135D..=0x135F
            | 0x1712..=0x1714
            | 0x1732..=0x1734
            | 0x1752..=0x1753
            | 0x1772..=0x1773
            | 0x17B4..=0x17B5
            | 0x17B7..=0x17BD
            | 0x17C6
            | 0x17C9..=0x17D3
            | 0x17DD
            | 0x180B..=0x180D
            | 0x1885..=0x1886
            | 0x18A9
            | 0x1920..=0x1922
            | 0x1927..=0x1928
            | 0x1932
            | 0x1939..=0x193B
            | 0x1A17..=0x1A18
            | 0x1A1B
            | 0x1A56
            | 0x1A58..=0x1A5E
            | 0x1A60
            | 0x1A62
            | 0x1A65..=0x1A6C
            | 0x1A73..=0x1A7C
            | 0x1A7F
            | 0x1AB0..=0x1AFF
            | 0x1B00..=0x1B03
            | 0x1B34
            | 0x1B36..=0x1B3A
            | 0x1B3C
            | 0x1B42
            | 0x1B6B..=0x1B73
            | 0x1B80..=0x1B81
            | 0x1BA2..=0x1BA5
            | 0x1BA8..=0x1BA9
            | 0x1BAB..=0x1BAD
            | 0x1BE6
            | 0x1BE8..=0x1BE9
            | 0x1BED
            | 0x1BEF..=0x1BF1
            | 0x1C2C..=0x1C33
            | 0x1C36..=0x1C37
            | 0x1CD0..=0x1CD2
            | 0x1CD4..=0x1CE0
            | 0x1CE2..=0x1CE8
            | 0x1CED
            | 0x1CF4
            | 0x1CF8..=0x1CF9
            | 0x1DC0..=0x1DFF
            | 0x200C
            | 0x20D0..=0x20F0
            | 0x2CEF..=0x2CF1
            | 0x2D7F
            | 0x2DE0..=0x2DFF
            | 0x302A..=0x302F
            | 0x3099..=0x309A
            | 0xA66F..=0xA672
            | 0xA674..=0xA67D
            | 0xA69E..=0xA69F
            | 0xA6F0..=0xA6F1
            | 0xA802
            | 0xA806
            | 0xA80B
            | 0xA825..=0xA826
            | 0xA8C4..=0xA8C5
            | 0xA8E0..=0xA8F1
            | 0xA926..=0xA92D
            | 0xA947..=0xA951
            | 0xA980..=0xA982
            | 0xA9B3
            | 0xA9B6..=0xA9B9
            | 0xA9BC..=0xA9BD
            | 0xA9E5
            | 0xAA29..=0xAA2E
            | 0xAA31..=0xAA32
            | 0xAA35..=0xAA36
            | 0xAA43
            | 0xAA4C
            | 0xAA7C
            | 0xAAB0
            | 0xAAB2..=0xAAB4
            | 0xAAB7..=0xAAB8
            | 0xAABE..=0xAABF
            | 0xAAC1
            | 0xAAEC..=0xAAED
            | 0xAAF6
            | 0xABE5
            | 0xABE8
            | 0xABED
            | 0xFB1E
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0x101FD
            | 0x102E0
            | 0x10376..=0x1037A
            | 0x10A01..=0x10A03
            | 0x10A05..=0x10A06
            | 0x10A0C..=0x10A0F
            | 0x10A38..=0x10A3A
            | 0x10A3F
            | 0x10AE5..=0x10AE6
            | 0x10D24..=0x10D27
            | 0x10EAB..=0x10EAC
            | 0x10F46..=0x10F50
            | 0x11001
            | 0x11038..=0x11046
            | 0x1107F..=0x11081
            | 0x110B3..=0x110B6
            | 0x110B9..=0x110BA
            | 0x11100..=0x11102
            | 0x11127..=0x1112B
            | 0x1112D..=0x11134
            | 0x11173
            | 0x11180..=0x11181
            | 0x111B6..=0x111BE
            | 0x111C9..=0x111CC
            | 0x1122F..=0x11231
            | 0x11234
            | 0x11236..=0x11237
            | 0x1123E
            | 0x112DF
            | 0x112E3..=0x112EA
            | 0x11300..=0x11301
            | 0x1133B..=0x1133C
            | 0x11340
            | 0x11366..=0x1136C
            | 0x11370..=0x11374
            | 0x11438..=0x1143F
            | 0x11442..=0x11444
            | 0x11446
            | 0x1145E
            | 0x114B3..=0x114B8
            | 0x114BA
            | 0x114BF..=0x114C0
            | 0x114C2..=0x114C3
            | 0x115B2..=0x115B5
            | 0x115BC..=0x115BD
            | 0x115BF..=0x115C0
            | 0x115DC..=0x115DD
            | 0x11633..=0x1163A
            | 0x1163D
            | 0x1163F..=0x11640
            | 0x116AB
            | 0x116AD
            | 0x116B0..=0x116B5
            | 0x116B7
            | 0x1171D..=0x1171F
            | 0x11722..=0x11725
            | 0x11727..=0x1172B
            | 0x1182F..=0x11837
            | 0x11839..=0x1183A
            | 0x1193B..=0x1193C
            | 0x1193E
            | 0x11943
            | 0x119D4..=0x119D7
            | 0x119DA..=0x119DB
            | 0x119E0
            | 0x11A01..=0x11A0A
            | 0x11A33..=0x11A38
            | 0x11A3B..=0x11A3E
            | 0x11A47
            | 0x11A51..=0x11A56
            | 0x11A59..=0x11A5B
            | 0x11A8A..=0x11A96
            | 0x11A98..=0x11A99
            | 0x11C30..=0x11C36
            | 0x11C38..=0x11C3D
            | 0x11C3F
            | 0x11C92..=0x11CA7
            | 0x11CAA..=0x11CB0
            | 0x11CB2..=0x11CB3
            | 0x11CB5..=0x11CB6
            | 0x11D31..=0x11D36
            | 0x11D3A
            | 0x11D3C..=0x11D3D
            | 0x11D3F..=0x11D45
            | 0x11D47
            | 0x11D90..=0x11D91
            | 0x11D95
            | 0x11D97
            | 0x11EF3..=0x11EF4
            | 0x16AF0..=0x16AF4
            | 0x16B30..=0x16B36
            | 0x16F4F
            | 0x16F8F..=0x16F92
            | 0x16FE4
            | 0x1BC9D..=0x1BC9E
            | 0x1D165..=0x1D169
            | 0x1D16D..=0x1D172
            | 0x1D17B..=0x1D182
            | 0x1D185..=0x1D18B
            | 0x1D1AA..=0x1D1AD
            | 0x1D242..=0x1D244
            | 0x1DA00..=0x1DA36
            | 0x1DA3B..=0x1DA6C
            | 0x1DA75
            | 0x1DA84
            | 0x1DA9B..=0x1DA9F
            | 0x1DAA1..=0x1DAAF
            | 0x1E000..=0x1E006
            | 0x1E008..=0x1E018
            | 0x1E01B..=0x1E021
            | 0x1E023..=0x1E024
            | 0x1E026..=0x1E02A
            | 0x1E130..=0x1E136
            | 0x1E2EC..=0x1E2EF
            | 0x1E8D0..=0x1E8D6
            | 0x1E944..=0x1E94A
            | 0xE0100..=0xE01EF
    )
}

fn is_zwj(ch: char) -> bool {
    ch == '\u{200D}'
}

fn is_extend(ch: char) -> bool {
    is_combining_mark(ch) || is_variation_selector(ch) || is_emoji_modifier(ch)
}

fn is_regional_indicator(ch: char) -> bool {
    matches!(ch as u32, 0x1F1E6..=0x1F1FF)
}

fn is_emoji_pictographic(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2300..=0x23FF | 0x2B00..=0x2BFF
    )
}

fn is_hangul_l(ch: char) -> bool {
    matches!(ch as u32, 0x1100..=0x115F | 0xA960..=0xA97C)
}

fn is_hangul_v(ch: char) -> bool {
    matches!(ch as u32, 0x1160..=0x11A7 | 0xD7B0..=0xD7C6)
}

fn is_hangul_t(ch: char) -> bool {
    matches!(ch as u32, 0x11A8..=0x11FF | 0xD7CB..=0xD7FB)
}

fn is_hangul_syllable(ch: char) -> bool {
    matches!(ch as u32, 0xAC00..=0xD7A3)
}

fn hangul_syllable_is_lv(ch: char) -> bool {
    let offset = (ch as u32).saturating_sub(0xAC00);
    offset.is_multiple_of(28)
}

fn hangul_joins(left: char, right: char) -> bool {
    if is_hangul_l(left) {
        return is_hangul_l(right) || is_hangul_v(right) || is_hangul_syllable(right);
    }
    if is_hangul_v(left) {
        return is_hangul_v(right) || is_hangul_t(right);
    }
    if is_hangul_t(left) {
        return is_hangul_t(right);
    }
    if is_hangul_syllable(left) {
        if hangul_syllable_is_lv(left) {
            return is_hangul_v(right) || is_hangul_t(right);
        }
        return is_hangul_t(right);
    }
    false
}

/// Previous grapheme-cluster boundary at or before `offset`.
pub(crate) fn prev_grapheme_boundary(text: &str, offset: usize) -> usize {
    let end = floor_char_boundary(text, offset);
    if end == 0 {
        return 0;
    }
    let mut start = prev_char_boundary(text, end);
    loop {
        if start == 0 {
            break;
        }
        let Some(cur) = char_at(text, start) else {
            break;
        };
        let prev_boundary = prev_char_boundary(text, start);
        let Some(prev) = char_at(text, prev_boundary) else {
            break;
        };
        if is_extend(cur) || is_zwj(cur) {
            start = prev_boundary;
            continue;
        }
        if is_zwj(prev) && is_emoji_pictographic(cur) {
            start = prev_boundary;
            continue;
        }
        if is_regional_indicator(cur) && is_regional_indicator(prev) {
            let before = count_regional_indicators_before(text, prev_boundary);
            if before.is_multiple_of(2) {
                start = prev_boundary;
                continue;
            }
        }
        if cur == '\n' && prev == '\r' {
            start = prev_boundary;
            break;
        }
        if hangul_joins(prev, cur) {
            start = prev_boundary;
            continue;
        }
        break;
    }
    start
}

fn count_regional_indicators_before(text: &str, boundary: usize) -> usize {
    let mut count = 0;
    for ch in text[..floor_char_boundary(text, boundary)].chars().rev() {
        if is_regional_indicator(ch) {
            count += 1;
        } else {
            break;
        }
    }
    count
}

/// Next grapheme-cluster boundary strictly after a boundary at `offset`.
pub(crate) fn next_grapheme_boundary(text: &str, offset: usize) -> usize {
    let len = text.len();
    let offset = floor_char_boundary(text, offset);
    if offset >= len {
        return len;
    }
    let Some(first) = char_at(text, offset) else {
        return len;
    };
    let mut end = offset + first.len_utf8();
    if first == '\r' && text[end..].starts_with('\n') {
        end += 1;
        return end;
    }
    let mut last = first;
    let mut ri_count = usize::from(is_regional_indicator(first));
    let mut after_zwj = false;
    while end < len {
        let Some(ch) = char_at(text, end) else {
            // `end` is always a char boundary, but keep the loop defensive.
            end = ceil_char_boundary(text, end + 1);
            continue;
        };
        let next_end = end + ch.len_utf8();
        if is_extend(ch) || is_zwj(ch) {
            end = next_end;
            after_zwj = is_zwj(ch);
            continue;
        }
        if after_zwj && is_emoji_pictographic(ch) {
            end = next_end;
            after_zwj = false;
            last = ch;
            continue;
        }
        if is_regional_indicator(ch) && ri_count == 1 {
            end = next_end;
            ri_count = 2;
            after_zwj = false;
            last = ch;
            continue;
        }
        if hangul_joins(last, ch) {
            end = next_end;
            after_zwj = false;
            last = ch;
            continue;
        }
        break;
    }
    end
}

/// True when `ch` is part of an identifier, number or directive word.
fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '.' | '$')
}

/// Move one word (or punctuation cluster) to the left of `offset`.
pub(crate) fn word_left(text: &str, offset: usize) -> usize {
    let mut pos = floor_char_boundary(text, offset.min(text.len()));
    // Skip whitespace immediately to the left of the caret.
    while pos > 0 {
        let prev = prev_grapheme_boundary(text, pos);
        let Some(ch) = char_at(text, prev) else {
            break;
        };
        if ch.is_whitespace() {
            pos = prev;
        } else {
            break;
        }
    }
    if pos == 0 {
        return 0;
    }
    let prev = prev_grapheme_boundary(text, pos);
    let Some(ch) = char_at(text, prev) else {
        return pos;
    };
    if is_word_char(ch) {
        while pos > 0 {
            let boundary = prev_grapheme_boundary(text, pos);
            let Some(candidate) = char_at(text, boundary) else {
                break;
            };
            if is_word_char(candidate) {
                pos = boundary;
            } else {
                break;
            }
        }
        pos
    } else {
        prev
    }
}

/// Move one word (or punctuation cluster) to the right of `offset`.
pub(crate) fn word_right(text: &str, offset: usize) -> usize {
    let len = text.len();
    let mut pos = floor_char_boundary(text, offset);
    // Skip whitespace after the caret.
    while pos < len {
        let Some(ch) = char_at(text, pos) else {
            break;
        };
        if ch.is_whitespace() {
            pos = next_grapheme_boundary(text, pos);
        } else {
            break;
        }
    }
    if pos >= len {
        return len;
    }
    let Some(cur) = char_at(text, pos) else {
        return len;
    };
    if is_word_char(cur) {
        while pos < len {
            let Some(ch) = char_at(text, pos) else {
                break;
            };
            if is_word_char(ch) {
                pos = next_grapheme_boundary(text, pos);
            } else {
                break;
            }
        }
        pos
    } else {
        next_grapheme_boundary(text, pos)
    }
}

/// Word range around `offset` for double-click selection.
pub(crate) fn word_span_at(text: &str, offset: usize) -> Option<(usize, usize)> {
    let offset = floor_char_boundary(text, offset.min(text.len()));
    let mut probe = None;
    if let Some(ch) = char_at(text, offset)
        && is_word_char(ch)
    {
        probe = Some(offset);
    }
    if probe.is_none() && offset > 0 {
        let prev = prev_grapheme_boundary(text, offset);
        if let Some(ch) = char_at(text, prev)
            && is_word_char(ch)
        {
            probe = Some(prev);
        }
    }
    let mut start = probe?;
    while start > 0 {
        let prev = prev_grapheme_boundary(text, start);
        let Some(ch) = char_at(text, prev) else {
            break;
        };
        if is_word_char(ch) {
            start = prev;
        } else {
            break;
        }
    }
    let mut end = start;
    while end < text.len() {
        let Some(ch) = char_at(text, end) else {
            break;
        };
        if is_word_char(ch) {
            end = next_grapheme_boundary(text, end);
        } else {
            break;
        }
    }
    Some((start, end))
}
