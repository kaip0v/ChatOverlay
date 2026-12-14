use egui::{Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions, Vec2};
use std::collections::HashMap;

const ATLAS_PNG: &[u8] = include_bytes!("../assets/emojis/twemoji_32.png");
const ATLAS_TSV: &str = include_str!("../assets/emojis/twemoji_map.tsv");
const ATLAS_COLS: usize = 44;
const ATLAS_ROWS: usize = 43;
const ATLAS_CELL: f32 = 36.0;
const ATLAS_SPRITE: f32 = 32.0;
const ATLAS_PAD: f32 = 2.0;

#[derive(Debug, Clone)]
pub struct EmojiEntry {
    pub index: u16,
    pub unicode: String,
    pub primary: String,
    pub shortcodes: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum TextOrEmoji<'a> {
    Text(&'a str),
    Emoji { unicode: &'a str, index: u16 },
}

pub struct EmojiRegistry {
    entries: Vec<EmojiEntry>,
    unicode_to_idx: HashMap<String, u16>,
    shortcode_to_idx: HashMap<String, u16>,
    max_unicode_bytes: usize,
    atlas_tex: Option<TextureHandle>,
    atlas_size: Vec2,
}

impl EmojiRegistry {
    pub fn load() -> Self {
        let mut entries = Vec::new();
        let mut unicode_to_idx = HashMap::new();
        let mut shortcode_to_idx = HashMap::new();
        let mut max_unicode_bytes = 0usize;

        for line in ATLAS_TSV.lines() {
            let mut parts = line.split('\t');
            let Some(idx_s) = parts.next() else { continue };
            let Some(uni) = parts.next() else { continue };
            let Some(primary) = parts.next() else { continue };
            let all_sc = parts.next().unwrap_or(primary);

            let Ok(index) = idx_s.parse::<u16>() else { continue };
            let shortcodes: Vec<String> = all_sc
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            if shortcodes.is_empty() || uni.is_empty() {
                continue;
            }

            max_unicode_bytes = max_unicode_bytes.max(uni.len());
            unicode_to_idx.entry(uni.to_string()).or_insert(index);
            let no_fe0f: String = uni.chars().filter(|&c| c != '\u{FE0F}').collect();
            if !no_fe0f.is_empty() {
                unicode_to_idx.entry(no_fe0f).or_insert(index);
            }

            for sc in &shortcodes {
                shortcode_to_idx.entry(sc.clone()).or_insert(index);
                let hyphen = sc.replace('_', "-");
                if hyphen != *sc {
                    shortcode_to_idx.entry(hyphen).or_insert(index);
                }
            }

            entries.push(EmojiEntry {
                index,
                unicode: uni.to_string(),
                primary: primary.to_string(),
                shortcodes,
            });
        }

        // Common chat emoticon alias
        if let Some(&idx) = shortcode_to_idx.get("heart") {
            shortcode_to_idx.entry("3".to_string()).or_insert(idx);
        }

        Self {
            entries,
            unicode_to_idx,
            shortcode_to_idx,
            max_unicode_bytes,
            atlas_tex: None,
            atlas_size: Vec2::new(ATLAS_COLS as f32 * ATLAS_CELL, ATLAS_ROWS as f32 * ATLAS_CELL),
        }
    }

    pub fn ensure_texture(&mut self, ctx: &egui::Context) {
        if self.atlas_tex.is_some() {
            return;
        }
        if let Ok(icon) = eframe::icon_data::from_png_bytes(ATLAS_PNG) {
            let w = icon.width as usize;
            let h = icon.height as usize;
            self.atlas_size = Vec2::new(w as f32, h as f32);
            let image = ColorImage::from_rgba_unmultiplied([w, h], &icon.rgba);
            let tex = ctx.load_texture("twemoji_atlas_32", image, TextureOptions::LINEAR);
            self.atlas_tex = Some(tex);
        }
    }

    pub fn uv_for(&self, index: u16) -> Rect {
        let col = (index as usize) % ATLAS_COLS;
        let row = (index as usize) / ATLAS_COLS;
        let aw = self.atlas_size.x.max(1.0);
        let ah = self.atlas_size.y.max(1.0);
        // Sample 0.5px into the 2px transparent cell gutter on every side so GL_LINEAR
        // anti-aliases full-bleed round emojis smoothly without squaring off rims or neighbor bleed.
        let x0 = (col as f32 * ATLAS_CELL + ATLAS_PAD - 0.5) / aw;
        let y0 = (row as f32 * ATLAS_CELL + ATLAS_PAD - 0.5) / ah;
        let x1 = (col as f32 * ATLAS_CELL + ATLAS_PAD + ATLAS_SPRITE + 0.5) / aw;
        let y1 = (row as f32 * ATLAS_CELL + ATLAS_PAD + ATLAS_SPRITE + 0.5) / ah;
        Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
    }

    pub fn draw_at(&self, painter: &egui::Painter, center: Pos2, size_px: f32, index: u16, alpha: u8) {
        let Some(ref tex) = self.atlas_tex else {
            return;
        };
        let rect = Rect::from_center_size(center, Vec2::splat(size_px));
        let uv = self.uv_for(index);
        painter.image(
            tex.id(),
            rect,
            uv,
            Color32::from_rgba_unmultiplied(255, 255, 255, alpha),
        );
    }

    pub fn lookup_shortcode(&self, code: &str) -> Option<&EmojiEntry> {
        let norm = code.trim().to_ascii_lowercase().replace('-', "_");
        let idx = self
            .shortcode_to_idx
            .get(&norm)
            .or_else(|| self.shortcode_to_idx.get(&code.trim().to_ascii_lowercase()))?;
        self.entries.get(*idx as usize)
    }

    pub fn match_emoji_at<'a>(&self, s: &'a str) -> Option<(usize, u16)> {
        if s.is_empty() {
            return None;
        }
        let first = s.chars().next()?;
        if first.is_ascii() {
            return None;
        }
        let max_scan = s.len().min(self.max_unicode_bytes.max(4));
        // Try longest valid UTF-8 prefix down to single char so ZWJ / FE0F sequences match greedily.
        let mut boundaries: Vec<usize> = s
            .char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .take_while(|&end| end <= max_scan)
            .collect();
        boundaries.reverse();
        for end in boundaries {
            if let Some(&idx) = self.unicode_to_idx.get(&s[..end]) {
                return Some((end, idx));
            }
        }
        None
    }

    pub fn split_text<'a>(&self, s: &'a str) -> Vec<TextOrEmoji<'a>> {
        let mut out = Vec::new();
        let mut cursor = 0usize;
        let mut i = 0usize;
        while i < s.len() {
            if let Some((len, idx)) = self.match_emoji_at(&s[i..]) {
                if i > cursor {
                    out.push(TextOrEmoji::Text(&s[cursor..i]));
                }
                out.push(TextOrEmoji::Emoji {
                    unicode: &s[i..i + len],
                    index: idx,
                });
                i += len;
                cursor = i;
            } else {
                let step = s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                i += step;
            }
        }
        if cursor < s.len() {
            out.push(TextOrEmoji::Text(&s[cursor..]));
        }
        out
    }

    /// Replaces `:shortcode:` tokens inside text with their Unicode Twemoji equivalents on send.
    pub fn replace_shortcodes_in_text(&self, input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let bytes = input.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b':' {
                if let Some(rel_end) = input[i + 1..].find(':') {
                    let candidate = &input[i + 1..i + 1 + rel_end];
                    if !candidate.is_empty()
                        && candidate.len() <= 48
                        && candidate
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+'))
                    {
                        if let Some(entry) = self.lookup_shortcode(candidate) {
                            out.push_str(&entry.unicode);
                            i += 1 + rel_end + 1;
                            continue;
                        }
                    }
                }
            }
            let ch_len = input[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            out.push_str(&input[i..i + ch_len]);
            i += ch_len;
        }
        out
    }

    /// Returns matching emoji entries sorted alphabetically (prefix matches first, then substring).
    pub fn suggest(&self, query: &str, limit: usize) -> Vec<&EmojiEntry> {
        let q = query.trim().to_ascii_lowercase().replace('-', "_");
        if q.is_empty() {
            return Vec::new();
        }
        let mut matches: Vec<(u8, &EmojiEntry)> = Vec::new();
        for entry in &self.entries {
            if entry.primary.starts_with(&q) {
                matches.push((0, entry));
            } else if entry.shortcodes.iter().any(|sc| sc.starts_with(&q)) {
                matches.push((1, entry));
            } else if entry.primary.contains(&q) {
                matches.push((2, entry));
            } else if entry.shortcodes.iter().any(|sc| sc.contains(&q)) {
                matches.push((3, entry));
            }
        }
        matches.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then_with(|| a.primary.cmp(&b.primary)));
        matches.into_iter().take(limit).map(|(_, e)| e).collect()
    }
}

/// Extracts an active `:query` token immediately preceding the cursor (or end of text).
/// Returns `(byte_start_of_colon, byte_end_of_token, query_without_colon)`.
pub fn active_emoji_query(text: &str, cursor_char_idx: Option<usize>) -> Option<(usize, usize, String)> {
    let end_byte = match cursor_char_idx {
        Some(ci) => text
            .char_indices()
            .nth(ci)
            .map(|(b, _)| b)
            .unwrap_or(text.len()),
        None => text.len(),
    };
    let prefix = &text[..end_byte];
    let colon_pos = prefix.rfind(':')?;
    // Require `:` at start of string or right after whitespace so URLs (`https://`) don't trigger.
    if colon_pos > 0 {
        let prev = prefix[..colon_pos].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let query = &prefix[colon_pos + 1..];
    if query.is_empty() || query.len() > 32 {
        return None;
    }
    if !query
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+'))
    {
        return None;
    }
    Some((colon_pos, end_byte, query.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_registry_loads_discord_aliases_and_replaces_shortcodes() {
        let reg = EmojiRegistry::load();
        assert!(reg.entries.len() > 1500);
        let rose = reg.lookup_shortcode("wilted_rose").expect("wilted_rose");
        assert_eq!(rose.unicode, "🥀");
        assert_eq!(
            reg.replace_shortcodes_in_text("RIP :wilted_rose: :sob: :unknown_xyz:"),
            "RIP 🥀 😭 :unknown_xyz:"
        );
        let sug = reg.suggest("wilt", 10);
        assert!(sug.iter().any(|e| e.primary == "wilted_rose"));

        let q = active_emoji_query("Hello there! :s", None).unwrap();
        assert_eq!(q.2, "s");
        assert!(active_emoji_query("https://example.com", None).is_none());

        let uv0 = reg.uv_for(0);
        assert!(uv0.min.x > 0.0 && uv0.max.x < (36.0 / (44.0 * 36.0)));
        assert!(uv0.min.y > 0.0 && uv0.max.y < (36.0 / (43.0 * 36.0)));
    }
}
