use crate::protocol::{
    MessageKind, MAX_BUILD_CODE_LEN, MAX_GROUP_TITLE_LEN, MAX_MESSAGE_LEN, MIN_BUILD_CODE_LEN,
};

fn is_emoji_codepoint(ch: char) -> bool {
    let code = ch as u32;
    matches!(code, 0x203C..=0x3299 | 0x1F000..=0x1FAFF | 0xFE0F | 0x200D)
}

/// Checks if a character is a dangerous directional override, invisible spam, filler, or control char.
fn is_disallowed_char(ch: char) -> bool {
    if ch == '\n' {
        return false;
    }
    if ch.is_control() {
        return true;
    }
    let code = ch as u32;
    matches!(
        code,
        0x00AD // Soft hyphen
        | 0x034F // Combining grapheme joiner
        | 0x061C // Arabic letter mark
        | 0x06DD // Arabic end of ayah
        | 0x070F // Syriac abbreviation mark
        | 0x115F..=0x1160 // Hangul Jungseong/Choseong fillers
        | 0x1680 // Ogham space mark (renders invisible/blank in some fonts)
        | 0x17B4..=0x17B5 // Khmer vowel inherent invisible chars
        | 0x180B..=0x180F // Mongolian free variation selectors & vowel separator
        | 0x200B..=0x200F // Zero-width & LRM/RLM
        | 0x202A..=0x202E // Bidi embeddings/overrides
        | 0x2060..=0x206F // Word joiner, invisible operators, bidi isolates
        | 0x2800 // Braille pattern blank (invisible spoofing)
        | 0x3164 // Hangul filler
        | 0xFE00..=0xFE0F // Variation selectors
        | 0xFEFF // BOM / ZWNBSP
        | 0xFFA0 // Halfwidth hangul filler
        | 0xFFF0..=0xFFFC // Specials & Object Replacement Char
        | 0x1BCA0..=0x1BCA3 // Shorthand format controls
        | 0x1D173..=0x1D17A // Musical format controls
        | 0xE0000..=0xE007F // Unicode Tag block (invisible ASCII smuggling)
        | 0xE0100..=0xE01EF // Variation selectors supplement
    )
}

/// Checks if a character is a Unicode combining / diacritical mark across major scripts
/// (including stacked Tibetan/Brahmic/Khmer/Myanmar marks used in Zalgo/height-DoS payloads).
fn is_combining_mark(ch: char) -> bool {
    let code = ch as u32;
    matches!(
        code,
        0x0300..=0x036F   // Combining Diacritical Marks
        | 0x0483..=0x0489 // Cyrillic combining marks
        | 0x0591..=0x05BD // Hebrew points & accents
        | 0x05BF
        | 0x05C1..=0x05C2
        | 0x05C4..=0x05C5
        | 0x05C7
        | 0x0610..=0x061A // Arabic honorifics
        | 0x064B..=0x065F // Arabic harakat
        | 0x0670
        | 0x06D6..=0x06DC
        | 0x06DF..=0x06E4
        | 0x06E7..=0x06E8
        | 0x06EA..=0x06ED
        | 0x0730..=0x074A // Syriac
        | 0x07A6..=0x07B0 // Thaana
        | 0x0900..=0x0903 // Devanagari
        | 0x093A..=0x094F
        | 0x0951..=0x0957
        | 0x0962..=0x0963
        | 0x0981..=0x0983 // Bengali
        | 0x09BC..=0x09CD
        | 0x0A01..=0x0A51 // Gurmukhi
        | 0x0B01..=0x0B57 // Oriya
        | 0x0C00..=0x0C63 // Telugu
        | 0x0D00..=0x0D63 // Malayalam
        | 0x0E31 // Thai
        | 0x0E34..=0x0E3A
        | 0x0E47..=0x0E4E
        | 0x0F18..=0x0F19 // Tibetan stacked combining marks
        | 0x0F35
        | 0x0F37
        | 0x0F39
        | 0x0F71..=0x0F87
        | 0x0F8D..=0x0FBC
        | 0x0FC6
        | 0x102B..=0x103E // Myanmar
        | 0x1712..=0x1734 // Tagalog/Hanunoo
        | 0x17B6..=0x17D3 // Khmer
        | 0x18A9          // Mongolian
        | 0x1AB0..=0x1AFF // Combining Diacritical Marks Extended
        | 0x1B00..=0x1B44 // Balinese
        | 0x1B6B..=0x1B73
        | 0x1DC0..=0x1DFF // Combining Diacritical Marks Supplement
        | 0x20D0..=0x20FF // Combining Diacritical Marks for Symbols & Enclosing
        | 0x2CEF..=0x2CF1 // Coptic
        | 0x2DE0..=0x2DFF // Cyrillic Extended-A
        | 0xA66F..=0xA67F // Cyrillic Extended-B
        | 0xA69E..=0xA69F
        | 0xFE20..=0xFE2F // Combining Half Marks
        | 0x11000..=0x11FFF // Brahmic combining marks
        | 0x1D165..=0x1D1AD // Musical combining marks
    )
}

fn is_blank_or_whitespace(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch as u32,
            0x00A0 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000
        )
}

/// Sanitizes incoming message text on the server (and client defense-in-depth):
/// - Replaces `\r\n`, `\r`, `\n`, `\u{2028}`, `\u{2029}` with spaces (no multi-line gaps)
/// - Strips disallowed control / bidi-override / tag / filler / invisible characters
/// - Prevents leading/floating combining marks and caps combining runs at 2 (anti-Zalgo)
/// - Collapses excessive whitespace and caps length at `MAX_MESSAGE_LEN`
pub fn sanitize_message_text(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    // Bound raw scan length to prevent CPU spikes on malformed huge inputs
    let bounded: String = raw.chars().take(MAX_MESSAGE_LEN * 8).collect();
    let normalized = bounded
        .replace("\r\n", " ")
        .replace(['\r', '\n', '\u{2028}', '\u{2029}'], " ");

    let mut out = String::with_capacity(normalized.len().min(MAX_MESSAGE_LEN * 4));
    let mut combining_run = 0u8;
    let mut char_count = 0usize;
    let mut consecutive_spaces = 0usize;
    let mut last_was_base = false;
    let mut last_was_emoji = false;
    let mut emoji_joiners_run = 0u8;

    let chars: Vec<char> = normalized.trim().chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        let code = ch as u32;
        if code == 0xFE0F {
            if last_was_emoji && emoji_joiners_run < 4 {
                emoji_joiners_run += 1;
                if char_count >= MAX_MESSAGE_LEN {
                    break;
                }
                out.push(ch);
                char_count += 1;
            }
            continue;
        }
        if code == 0x200D {
            let next_is_emoji = chars.get(idx + 1).copied().map(is_emoji_codepoint).unwrap_or(false);
            if last_was_emoji && next_is_emoji && emoji_joiners_run < 4 {
                emoji_joiners_run += 1;
                if char_count >= MAX_MESSAGE_LEN {
                    break;
                }
                out.push(ch);
                char_count += 1;
            }
            continue;
        }
        if is_disallowed_char(ch) {
            continue;
        }

        if is_combining_mark(ch) {
            // Never allow combining marks at the start or attached to whitespace/newline
            if !last_was_base || combining_run >= 2 {
                continue;
            }
            combining_run += 1;
        } else if is_blank_or_whitespace(ch) {
            combining_run = 0;
            last_was_base = false;
            last_was_emoji = false;
            emoji_joiners_run = 0;
            if consecutive_spaces >= 2 {
                continue;
            }
            consecutive_spaces += 1;
            if char_count >= MAX_MESSAGE_LEN {
                break;
            }
            // Normalize exotic spaces (like NBSP / Ideographic space) to plain ASCII space
            out.push(' ');
            char_count += 1;
            continue;
        } else {
            combining_run = 0;
            consecutive_spaces = 0;
            last_was_base = true;
            last_was_emoji = is_emoji_codepoint(ch);
            if !last_was_emoji {
                emoji_joiners_run = 0;
            }
        }

        if char_count >= MAX_MESSAGE_LEN {
            break;
        }
        out.push(ch);
        char_count += 1;
    }

    let trimmed = out.trim().to_string();
    if trimmed.is_empty() || !trimmed.chars().any(|c| !is_blank_or_whitespace(c) && !is_combining_mark(c)) {
        None
    } else {
        Some(trimmed)
    }
}

/// Formats RP / OOC prefixes according to ChatOverlay spec (Section 9):
/// - `/me action` -> `*action*` (RpAction)
/// - `/b text`, `(( text`, `// text` -> `// text` (Ooc)
pub fn classify_and_format_message(sanitized: &str) -> (MessageKind, String) {
    if let Some(rest) = sanitized.strip_prefix("/me ") {
        let body = rest.trim();
        if !body.is_empty() {
            return (MessageKind::RpAction, format!("*{body}*"));
        }
    }

    for prefix in ["/b ", "(( ", "// "] {
        if let Some(rest) = sanitized.strip_prefix(prefix) {
            let body = rest.trim();
            if !body.is_empty() {
                return (MessageKind::Ooc, format!("// {body}"));
            }
        }
    }

    if let Some(rest) = sanitized.strip_prefix("((") {
        let body = rest.trim();
        if !body.is_empty() {
            return (MessageKind::Ooc, format!("// {body}"));
        }
    }

    if let Some(rest) = sanitized.strip_prefix("//") {
        let body = rest.trim();
        if !body.is_empty() {
            return (MessageKind::Ooc, format!("// {body}"));
        }
    }

    (MessageKind::Normal, sanitized.to_string())
}

pub fn validate_username(username: &str) -> bool {
    let len = username.chars().count();
    if !(crate::protocol::MIN_USERNAME_LEN..=crate::protocol::MAX_USERNAME_LEN).contains(&len) {
        return false;
    }
    username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Sanitizes a single-line display name (strips newlines, control, bidi/invisible chars, caps at 32 chars).
pub fn sanitize_display_name(raw: &str) -> Option<String> {
    sanitize_custom_tag(raw, 32)
}

/// Sanitizes a single-line custom tag (prefix, nick, suffix) capped at `max_chars`.
pub fn sanitize_custom_tag(raw: &str, max_chars: usize) -> Option<String> {
    let single_line = raw.replace(['\r', '\n', '\t', '\u{2028}', '\u{2029}'], " ");
    let cleaned = sanitize_message_text(&single_line)?;
    let collapsed: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let capped: String = collapsed.chars().take(max_chars).collect();
    if capped.is_empty() || !capped.chars().any(|c| !is_blank_or_whitespace(c) && !is_combining_mark(c)) {
        None
    } else {
        Some(capped)
    }
}

/// Validates and normalizes `#RRGGBB` hex colors.
pub fn validate_hex_color(raw: &str) -> Option<String> {
    let s = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", s.to_ascii_uppercase()))
}

pub fn parse_hex_rgb(raw: &str) -> Option<[u8; 3]> {
    let s = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some([r, g, b])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NickColorSpec {
    Solid([u8; 3]),
    Gradient(Vec<[u8; 3]>),
    GradientFull(Vec<[u8; 3]>),
    Shimmer(Vec<[u8; 3]>),
    ShimmerFull(Vec<[u8; 3]>),
}

impl NickColorSpec {
    pub fn is_shimmer(&self) -> bool {
        matches!(self, Self::Shimmer(_) | Self::ShimmerFull(_))
    }

    pub fn is_full_span(&self) -> bool {
        matches!(self, Self::GradientFull(_) | Self::ShimmerFull(_))
    }
}

/// Validates a custom nick color string:
/// - `#RRGGBB` (solid color)
/// - `grad:#RRGGBB,#RRGGBB[,...]` / `grad-full:#RRGGBB,...` (static gradient, 2..=4 stops)
/// - `shimmer:#RRGGBB,#RRGGBB[,...]` / `shimmer-full:#RRGGBB,...` (animated shimmering gradient, 2..=4 stops)
pub fn validate_nick_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    for prefix in ["grad-full:", "grad:", "shimmer-full:", "shimmer:"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let stops = parse_stop_list(rest)?;
            return Some(format!("{prefix}{}", stops.join(",")));
        }
    }
    validate_hex_color(trimmed)
}

fn parse_stop_list(raw: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let norm = validate_hex_color(part)?;
        out.push(norm);
        if out.len() > 4 {
            return None;
        }
    }
    if out.len() < 2 {
        return None;
    }
    Some(out)
}

pub fn parse_nick_color(raw: &str) -> Option<NickColorSpec> {
    let trimmed = raw.trim();
    let specs: [(&str, fn(Vec<[u8; 3]>) -> NickColorSpec); 4] = [
        ("grad-full:", NickColorSpec::GradientFull),
        ("grad:", NickColorSpec::Gradient),
        ("shimmer-full:", NickColorSpec::ShimmerFull),
        ("shimmer:", NickColorSpec::Shimmer),
    ];
    for (prefix, ctor) in specs {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let stops: Option<Vec<[u8; 3]>> = rest.split(',').map(parse_hex_rgb).collect();
            let stops = stops.filter(|v| (2..=4).contains(&v.len()))?;
            return Some(ctor(stops));
        }
    }
    parse_hex_rgb(trimmed).map(NickColorSpec::Solid)
}

/// Deterministic procedural color derived from the nickname's characters.
/// Produces pleasant, unique neutral-vibrant colors without overly dark or overly bright shades.
pub fn procedural_nick_rgb(nickname: &str) -> [u8; 3] {
    let trimmed = nickname.trim();
    let mut hash: u64 = 0xcbf29ce484222325;
    for (idx, ch) in trimmed.chars().enumerate() {
        let c = ch as u64;
        hash ^= c.wrapping_add((idx as u64).wrapping_mul(131));
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash ^= trimmed.len() as u64;
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xff51afd7ed558ccd);
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xc4ceb9fe1a85ec53);
    hash ^= hash >> 33;

    let hue = ((hash & 0xFFFF) as f32 / 65536.0) * 360.0;
    let sat = 0.50 + (((hash >> 16) & 0xFF) as f32 / 255.0) * 0.18; // 50%..68%
    let mut light = 0.62 + (((hash >> 24) & 0xFF) as f32 / 255.0) * 0.10; // 62%..72%

    // Perceptual compensation so yellows/greens aren't glaring and deep blues/purples stay legible
    if (45.0..=170.0).contains(&hue) {
        light -= 0.04;
    } else if (215.0..=285.0).contains(&hue) {
        light += 0.04;
    }

    hsl_to_rgb(hue, sat, light.clamp(0.56, 0.76))
}

fn hsl_to_rgb(h_deg: f32, s: f32, l: f32) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h = h_deg / 60.0;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let (r1, g1, b1) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c * 0.5;
    [
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Validates a badge key (`alpha_tester`, `developer`, `bug_hunter`, etc.).
pub fn validate_badge_id(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() || s.len() > 32 {
        return None;
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return None;
    }
    Some(s)
}

/// Validates a long cryptographic client build code (`32..=128` chars of `[A-Za-z0-9_-]`).
pub fn validate_build_code(raw: &str) -> Option<String> {
    let s = raw.trim();
    if !(MIN_BUILD_CODE_LEN..=MAX_BUILD_CODE_LEN).contains(&s.len()) {
        return None;
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(s.to_string())
}

pub fn validate_room_id(room_id: &str) -> bool {
    if room_id.is_empty() || room_id.len() > 128 {
        return false;
    }
    if !room_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_'))
    {
        return false;
    }
    if let Some(rest) = room_id.strip_prefix("inst:") {
        let mut parts = rest.split(':');
        return matches!(
            (parts.next(), parts.next(), parts.next()),
            (Some(a), Some(b), None)
                if !a.is_empty()
                    && a.len() <= 24
                    && a.chars().all(|c| c.is_ascii_digit())
                    && !b.is_empty()
                    && b.len() <= 64
                    && b.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        );
    }
    if let Some(rest) = room_id.strip_prefix("dm:") {
        let mut parts = rest.split(':');
        return matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if !a.is_empty() && !b.is_empty());
    }
    if let Some(rest) = room_id.strip_prefix("world:") {
        return !rest.is_empty() && !rest.starts_with(':') && !rest.ends_with(':');
    }
    if let Some(rest) = room_id.strip_prefix("chan:") {
        return !rest.is_empty() && !rest.contains(':');
    }
    if let Some(rest) = room_id.strip_prefix("group:") {
        return !rest.is_empty() && !rest.contains(':');
    }
    false
}

pub fn sanitize_group_title(raw: &str) -> Option<String> {
    let cleaned = sanitize_custom_tag(raw, MAX_GROUP_TITLE_LEN)?;
    if cleaned.chars().count() < 2 {
        None
    } else {
        Some(cleaned)
    }
}

/// Converts text typed in EN QWERTY layout into RU ЙЦУКЕН layout for sent messages
/// (e.g. `"ghbdtn rfr e nt,z ltkf"` -> `"привет как у тебя дела"`),
/// preserving RP/OOC command prefixes (`/me `, `/b `, `(( `, `// `), `@mentions`, URLs, and Cyrillic words.
pub fn convert_qwerty_to_russian_layout(input: &str) -> String {
    let (prefix, body) = split_command_prefix(input);
    let mut out = String::with_capacity(input.len() * 2);
    out.push_str(prefix);

    let mut i = 0usize;
    let bytes = body.as_bytes();
    while i < bytes.len() {
        let ch = body[i..].chars().next().unwrap();
        if ch.is_whitespace() {
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let start = i;
        while i < bytes.len() {
            let c = body[i..].chars().next().unwrap();
            if c.is_whitespace() {
                break;
            }
            i += c.len_utf8();
        }
        let token = &body[start..i];
        if should_preserve_token(token) {
            out.push_str(token);
        } else {
            for c in token.chars() {
                out.push(map_qwerty_char_to_ru(c));
            }
        }
    }
    out
}

fn split_command_prefix(input: &str) -> (&str, &str) {
    for p in ["/me ", "/b ", "(( ", "// "] {
        if let Some(rest) = input.strip_prefix(p) {
            return (&input[..p.len()], rest);
        }
    }
    for p in ["((", "//"] {
        if let Some(rest) = input.strip_prefix(p) {
            return (&input[..p.len()], rest);
        }
    }
    ("", input)
}

fn should_preserve_token(token: &str) -> bool {
    if token.starts_with('@') && token.len() > 1 {
        return true;
    }
    let lower = token.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return true;
    }
    // If token already contains Cyrillic letters, assume the user typed it in Russian layout
    token.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

fn map_qwerty_char_to_ru(ch: char) -> char {
    match ch {
        'q' => 'й',
        'w' => 'ц',
        'e' => 'у',
        'r' => 'к',
        't' => 'е',
        'y' => 'н',
        'u' => 'г',
        'i' => 'ш',
        'o' => 'щ',
        'p' => 'з',
        '[' => 'х',
        ']' => 'ъ',
        'a' => 'ф',
        's' => 'ы',
        'd' => 'в',
        'f' => 'а',
        'g' => 'п',
        'h' => 'р',
        'j' => 'о',
        'k' => 'л',
        'l' => 'д',
        ';' => 'ж',
        '\'' => 'э',
        'z' => 'я',
        'x' => 'ч',
        'c' => 'с',
        'v' => 'м',
        'b' => 'и',
        'n' => 'т',
        'm' => 'ь',
        ',' => 'б',
        '.' => 'ю',
        '/' => '.',
        '`' => 'ё',
        'Q' => 'Й',
        'W' => 'Ц',
        'E' => 'У',
        'R' => 'К',
        'T' => 'Е',
        'Y' => 'Н',
        'U' => 'Г',
        'I' => 'Ш',
        'O' => 'Щ',
        'P' => 'З',
        '{' => 'Х',
        '}' => 'Ъ',
        'A' => 'Ф',
        'S' => 'Ы',
        'D' => 'В',
        'F' => 'А',
        'G' => 'П',
        'H' => 'Р',
        'J' => 'О',
        'K' => 'Л',
        'L' => 'Д',
        ':' => 'Ж',
        '"' => 'Э',
        'Z' => 'Я',
        'X' => 'Ч',
        'C' => 'С',
        'V' => 'М',
        'B' => 'И',
        'N' => 'Т',
        'M' => 'Ь',
        '<' => 'Б',
        '>' => 'Ю',
        '?' => ',',
        '~' => 'Ё',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_bidi_tags_fillers_and_limits_len() {
        let dirty = "hi\u{202E}evil\u{200B}\u{E0061}\u{E0062}!";
        assert_eq!(sanitize_message_text(dirty).as_deref(), Some("hievil!"));

        // Invisible filler-only payloads must be rejected
        assert_eq!(sanitize_message_text("\u{3164}\u{2800}\u{200B}\u{3000}"), None);

        // Leading combining marks and multi-script Zalgo are neutralized
        let zalgo = "\u{0301}\u{0488}П\u{0301}\u{0302}\u{0489}\u{0303}р \u{0301}и";
        let clean_z = sanitize_message_text(zalgo).unwrap();
        assert_eq!(clean_z, "П\u{0301}\u{0302}р и");

        // Newlines replaced with spaces (no multi-line message splitting)
        let flood = "a\nb\nc\nd\ne\nf\ng";
        let clean_flood = sanitize_message_text(flood).unwrap();
        assert_eq!(clean_flood, "a b c d e f g");
        assert!(!clean_flood.contains('\n'));

        let long = "a".repeat(300);
        let cleaned = sanitize_message_text(&long).unwrap();
        assert_eq!(cleaned.chars().count(), MAX_MESSAGE_LEN);

        // Tibetan stacked Zalgo + bidi isolates + space flood
        let adv = format!("A\u{0F71}\u{0F72}\u{0F74}\u{0F7A}\u{2066}\u{2069}{}\u{1680}B", " ".repeat(40));
        assert_eq!(sanitize_message_text(&adv).as_deref(), Some("A\u{0F71}\u{0F72}  B"));

        // Emoji ZWJ and VS16 preserved inside emoji sequences, stripped on plain text
        assert_eq!(
            sanitize_message_text("🥀 ❤️ 🤷‍♂️ hi\u{FE0F}\u{200D}yo").as_deref(),
            Some("🥀 ❤️ 🤷‍♂️ hiyo")
        );
    }

    #[test]
    fn sanitize_display_name_blocks_control_and_line_breaks() {
        assert_eq!(
            sanitize_display_name("Evil\r\nAdmin\u{202E}Name").as_deref(),
            Some("Evil AdminName")
        );
        assert_eq!(sanitize_display_name("\u{2028}\u{3164}\u{200B}"), None);
    }

    #[test]
    fn classify_rp_and_ooc() {
        assert_eq!(
            classify_and_format_message("/me waves hand"),
            (MessageKind::RpAction, "*waves hand*".to_string())
        );
        assert_eq!(
            classify_and_format_message("/b brb"),
            (MessageKind::Ooc, "// brb".to_string())
        );
        assert_eq!(
            classify_and_format_message("(( afk"),
            (MessageKind::Ooc, "// afk".to_string())
        );
    }

    #[test]
    fn validate_nick_color_supports_solid_grad_and_shimmer() {
        assert_eq!(validate_nick_color(" #ff8a65 ").as_deref(), Some("#FF8A65"));
        assert_eq!(
            validate_nick_color("grad:#ff00aa,#00ffaa").as_deref(),
            Some("grad:#FF00AA,#00FFAA")
        );
        assert_eq!(
            validate_nick_color("shimmer:#112233,#445566,#778899").as_deref(),
            Some("shimmer:#112233,#445566,#778899")
        );
        // Reject CSS / XSS injections and malformed specs
        assert!(validate_nick_color("red; background:url(javascript:alert(1))").is_none());
        assert!(validate_nick_color("grad:#112233").is_none());
        assert!(validate_nick_color("shimmer:#112233,#445566,#778899,#AABBCC,#DDEEFF").is_none());
        assert_eq!(
            validate_nick_color("shimmer-full:#ff0000,#00ff00,#0000ff").as_deref(),
            Some("shimmer-full:#FF0000,#00FF00,#0000FF")
        );
        assert_eq!(
            validate_nick_color("grad-full:#112233,#445566").as_deref(),
            Some("grad-full:#112233,#445566")
        );
        assert!(validate_nick_color("shimmer-full:#112233").is_none());
        assert!(validate_nick_color("grad-full:bad,#445566").is_none());
        let parsed = parse_nick_color("shimmer-full:#FF0000,#00FF00,#0000FF").unwrap();
        assert!(parsed.is_shimmer());
        assert!(parsed.is_full_span());
    }

    #[test]
    fn procedural_nick_color_is_deterministic_and_balanced() {
        let a1 = procedural_nick_rgb("player_one");
        let a2 = procedural_nick_rgb("player_one");
        let b = procedural_nick_rgb("eno_reyalp");
        assert_eq!(a1, a2);
        assert_ne!(a1, b);
        for rgb in [a1, b, procedural_nick_rgb("Alex_RP"), procedural_nick_rgb("Vega")] {
            let max_c = *rgb.iter().max().unwrap();
            let min_c = *rgb.iter().min().unwrap();
            assert!(max_c >= 120, "color too dark: {:?}", rgb);
            assert!(min_c <= 215, "color too washed/bright: {:?}", rgb);
        }
    }

    #[test]
    fn qwerty_to_russian_layout_works_for_chat_and_preserves_mentions_and_commands() {
        assert_eq!(
            convert_qwerty_to_russian_layout("ghbdtn rfr e nt,z ltkf"),
            "привет как у тебя дела"
        );
        assert_eq!(
            convert_qwerty_to_russian_layout("/me *eks,yekcz* @player_one ghbdtn/"),
            "/me *улыбнулся* @player_one привет."
        );
        assert_eq!(
            convert_qwerty_to_russian_layout("посмотри https://example.com rfr ltkf?"),
            "посмотри https://example.com как дела,"
        );
    }

    #[test]
    fn validate_room_and_build_code_reject_malformed() {
        assert!(validate_room_id("inst:891852901:abc-123"));
        assert!(!validate_room_id("inst:fakeplace:abc-123"));
        assert!(!validate_room_id("inst:"));
        assert!(!validate_room_id("inst:123:"));
        assert!(!validate_room_id("inst:1:2:3"));
        assert!(!validate_room_id("dm:u1"));
        assert!(validate_room_id("dm:u1:u2"));
        assert!(validate_room_id("group:abc123def"));
        assert!(!validate_room_id("group:"));
        assert!(!validate_room_id("group:bad space"));

        assert_eq!(sanitize_group_title("  Сквад   #1  ").unwrap(), "Сквад #1");
        assert!(sanitize_group_title("a").is_none());
        assert_eq!(
            sanitize_group_title(&"Ж".repeat(40)).unwrap().chars().count(),
            MAX_GROUP_TITLE_LEN
        );

        assert!(validate_build_code("a".repeat(64).as_str()).is_some());
        assert!(validate_build_code("5").is_none());
        assert!(validate_build_code("co-v4-20261129").is_none());
        assert!(validate_build_code("invalid!build$code_0000000000000000").is_none());
    }

    #[test]
    fn validate_cabinet_custom_nick_rules() {
        assert_eq!(validate_cabinet_custom_nick("Alex_99").unwrap(), "Alex_99");
        assert_eq!(validate_cabinet_custom_nick("Shadow Wolf").unwrap(), "Shadow Wolf");
        assert_eq!(validate_cabinet_custom_nick("A B C").unwrap(), "A B C");
        assert!(validate_cabinet_custom_nick("ab").is_err());
        assert!(validate_cabinet_custom_nick("ThisNickIsWayTooLongFor20").is_err());
        assert!(validate_cabinet_custom_nick(" Leading").is_err());
        assert!(validate_cabinet_custom_nick("Trailing ").is_err());
        assert!(validate_cabinet_custom_nick("Two  Spaces").is_err());
        assert!(validate_cabinet_custom_nick("___").is_err());
        assert!(validate_cabinet_custom_nick("Привет").is_err());
        assert!(validate_cabinet_custom_nick("Alex!").is_err());
    }
}

/// Validates a user-chosen visual nickname from `/cabinet`:
/// - 3..=20 ASCII chars
/// - Only English letters (`A-Z`, `a-z`), digits (`0-9`), `_`, and single spaces `' '` between words
/// - No leading/trailing spaces, no consecutive spaces, at least one alphanumeric char.
pub fn validate_cabinet_custom_nick(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if raw != trimmed {
        return Err("Пробелы в начале и конце никнейма запрещены");
    }
    let len = trimmed.chars().count();
    if !(3..=20).contains(&len) {
        return Err("Никнейм должен содержать от 3 до 20 символов");
    }
    if trimmed.contains("  ") {
        return Err("Нельзя использовать несколько пробелов подряд");
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ')
    {
        return Err("Разрешены только английские буквы, цифры, _ и одиночные пробелы между словами");
    }
    if !trimmed.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Err("Никнейм должен содержать хотя бы одну букву или цифру");
    }
    Ok(trimmed.to_string())
}
