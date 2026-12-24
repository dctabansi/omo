use std::env;
use std::io::Cursor;
use std::path::Path;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

use crate::buffer::{Row, Selection, char_display_width, sanitize_render_char};

const DARK_TMTHEME_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>name</key>
    <string>dark</string>
    <key>settings</key>
    <array>
        <dict>
            <key>settings</key>
            <dict>
                <key>background</key>
                <string>#080909</string>
                <key>foreground</key>
                <string>#BCBEC4</string>
                <key>caret</key>
                <string>#CED0D6</string>
                <key>selection</key>
                <string>#214283</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Doc Comment</string>
            <key>scope</key>
            <string>comment.block.documentation, comment.line.documentation</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#5F826B</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Comment</string>
            <key>scope</key>
            <string>comment</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#7A7E85</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>String Escape</string>
            <key>scope</key>
            <string>constant.character.escape</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#CF8E6D</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>String Regex</string>
            <key>scope</key>
            <string>string.regexp</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#42C3D4</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>String</string>
            <key>scope</key>
            <string>string, markup.raw</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#6AAB73</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Number</string>
            <key>scope</key>
            <string>constant.numeric</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#2AACB8</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Boolean &amp; Builtin Constant</string>
            <key>scope</key>
            <string>constant.language</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#CF8E6D</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Constant &amp; Property</string>
            <key>scope</key>
            <string>constant.character, constant.other, variable.other.constant, variable.other.member, variable.other.property, support.type.property-name, meta.mapping.key</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#C77DBB</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Control Flow</string>
            <key>scope</key>
            <string>keyword.control</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#CC7832</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Keyword, Storage, &amp; Builtin Type</string>
            <key>scope</key>
            <string>keyword, storage.type, storage.modifier, support.type.primitive, variable.language, punctuation.definition.interpolation</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#CF8E6D</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Function &amp; Method</string>
            <key>scope</key>
            <string>entity.name.function, support.function, variable.function</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#56A8F5</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Attribute &amp; Macro</string>
            <key>scope</key>
            <string>support.macro, entity.name.macro, meta.annotation, entity.other.attribute-name</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#B3AE60</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Lifetime &amp; Type Parameter</string>
            <key>scope</key>
            <string>storage.modifier.lifetime, entity.name.lifetime, entity.name.type.parameter</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#20999D</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Enum</string>
            <key>scope</key>
            <string>entity.name.enum</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#86985D</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Enum Member</string>
            <key>scope</key>
            <string>constant.other.enum, variable.other.enummember</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#6DA1AB</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Type, Struct, &amp; Trait</string>
            <key>scope</key>
            <string>entity.name.type, entity.name.struct, entity.name.trait, support.type, support.class</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#BCBEC4</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Tag &amp; Title</string>
            <key>scope</key>
            <string>entity.name.tag, markup.heading, entity.name.section</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#D5B778</string>
            </dict>
        </dict>
    </array>
</dict>
</plist>
"#;

const LIGHT_TMTHEME_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>name</key>
    <string>light</string>
    <key>settings</key>
    <array>
        <dict>
            <key>settings</key>
            <dict>
                <key>background</key>
                <string>#FFFFFF</string>
                <key>foreground</key>
                <string>#080808</string>
                <key>caret</key>
                <string>#000000</string>
                <key>selection</key>
                <string>#A6D2FF</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Comment</string>
            <key>scope</key>
            <string>comment, comment.block.documentation, comment.line.documentation</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#8C8C8C</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>String Escape</string>
            <key>scope</key>
            <string>constant.character.escape</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#0037A6</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>String &amp; Regex</string>
            <key>scope</key>
            <string>string, string.regexp, markup.raw</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#067D17</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Number</string>
            <key>scope</key>
            <string>constant.numeric</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#1750EB</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Boolean &amp; Builtin Constant</string>
            <key>scope</key>
            <string>constant.language</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#0033B3</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Constant, Property, &amp; Symbol</string>
            <key>scope</key>
            <string>constant.character, constant.other, variable.other.constant, variable.other.member, variable.other.property, support.type.property-name, meta.mapping.key, markup.heading, entity.name.section</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#871094</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Control Flow &amp; Special Variable</string>
            <key>scope</key>
            <string>keyword.control, variable.language</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#1C5DFE</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Keyword, Storage, Builtin Type, &amp; Tag</string>
            <key>scope</key>
            <string>keyword, storage.type, storage.modifier, support.type.primitive, entity.name.tag</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#0033B3</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Function &amp; Constructor</string>
            <key>scope</key>
            <string>entity.name.function, support.function, variable.function</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#00627A</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Macro</string>
            <key>scope</key>
            <string>support.macro, entity.name.macro</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#C27203</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Attribute &amp; Special Punctuation</string>
            <key>scope</key>
            <string>meta.annotation, entity.other.attribute-name, punctuation.definition.interpolation</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#9E880D</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Lifetime</string>
            <key>scope</key>
            <string>storage.modifier.lifetime, entity.name.lifetime</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#02906D</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Type Parameter</string>
            <key>scope</key>
            <string>entity.name.type.parameter</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#007E8A</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Interface &amp; Trait</string>
            <key>scope</key>
            <string>entity.name.trait, entity.name.interface</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#835DDA</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Enum Member</string>
            <key>scope</key>
            <string>constant.other.enum, variable.other.enummember</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#0E7FC5</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Type, Struct, &amp; Enum</string>
            <key>scope</key>
            <string>entity.name.type, entity.name.struct, entity.name.enum, support.type, support.class</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#A04908</string>
            </dict>
        </dict>
    </array>
</dict>
</plist>
"#;

const SEARCH_MATCH_BG_DARK: (u8, u8, u8) = (30, 77, 74);
const SEARCH_MATCH_FG_DARK: (u8, u8, u8) = (223, 225, 229);

const SEARCH_MATCH_BG_LIGHT: (u8, u8, u8) = (252, 218, 130);
const SEARCH_MATCH_FG_LIGHT: (u8, u8, u8) = (8, 8, 8);

const CONTRAST_DARK_TMTHEME_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>name</key>
    <string>contrast-dark</string>
    <key>settings</key>
    <array>
        <dict>
            <key>settings</key>
            <dict>
                <key>background</key>
                <string>#000000</string>
                <key>foreground</key>
                <string>#FFFFFF</string>
                <key>caret</key>
                <string>#FFFFFF</string>
                <key>selection</key>
                <string>#005CE6</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Comment</string>
            <key>scope</key>
            <string>comment, comment.block.documentation, comment.line.documentation</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#B0B6C2</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>String &amp; Regex</string>
            <key>scope</key>
            <string>string, string.regexp, markup.raw</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#5EFF8E</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Number</string>
            <key>scope</key>
            <string>constant.numeric</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#00F0FF</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Constant &amp; Property</string>
            <key>scope</key>
            <string>constant.character, constant.other, variable.other.constant, variable.other.member, variable.other.property, support.type.property-name, meta.mapping.key</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#FF75E6</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Keyword, Storage, &amp; Boolean</string>
            <key>scope</key>
            <string>keyword, keyword.control, storage.type, storage.modifier, constant.language, constant.character.escape, support.type.primitive, variable.language</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#FF9E3B</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Function &amp; Method</string>
            <key>scope</key>
            <string>entity.name.function, support.function, variable.function</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#4DC4FF</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Type, Struct, Trait, &amp; Macro</string>
            <key>scope</key>
            <string>entity.name.type, entity.name.struct, entity.name.enum, entity.name.trait, support.type, support.class, support.macro, entity.name.macro, meta.annotation, entity.other.attribute-name, entity.name.tag, markup.heading, entity.name.section</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#FFE14D</string>
            </dict>
        </dict>
    </array>
</dict>
</plist>
"#;

const CONTRAST_LIGHT_TMTHEME_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>name</key>
    <string>contrast-light</string>
    <key>settings</key>
    <array>
        <dict>
            <key>settings</key>
            <dict>
                <key>background</key>
                <string>#FFFFFF</string>
                <key>foreground</key>
                <string>#000000</string>
                <key>caret</key>
                <string>#000000</string>
                <key>selection</key>
                <string>#73B4FF</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Comment</string>
            <key>scope</key>
            <string>comment, comment.block.documentation, comment.line.documentation</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#4A4A4A</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>String &amp; Regex</string>
            <key>scope</key>
            <string>string, string.regexp, markup.raw</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#005A00</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Number</string>
            <key>scope</key>
            <string>constant.numeric</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#002DB3</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Constant &amp; Property</string>
            <key>scope</key>
            <string>constant.character, constant.other, variable.other.constant, variable.other.member, variable.other.property, support.type.property-name, meta.mapping.key, markup.heading, entity.name.section</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#7A007A</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Keyword, Storage, &amp; Boolean</string>
            <key>scope</key>
            <string>keyword, keyword.control, storage.type, storage.modifier, constant.language, constant.character.escape, support.type.primitive, variable.language, entity.name.tag</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#0000A8</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Function &amp; Method</string>
            <key>scope</key>
            <string>entity.name.function, support.function, variable.function</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#004D40</string>
            </dict>
        </dict>
        <dict>
            <key>name</key>
            <string>Type, Struct, Trait, &amp; Macro</string>
            <key>scope</key>
            <string>entity.name.type, entity.name.struct, entity.name.enum, entity.name.trait, support.type, support.class, support.macro, entity.name.macro, meta.annotation, entity.other.attribute-name</string>
            <key>settings</key>
            <dict>
                <key>foreground</key>
                <string>#7A2E00</string>
            </dict>
        </dict>
    </array>
</dict>
</plist>
"#;

/// Returns `true` when running inside the 16-color Linux virtual console (`TERM=linux`)
/// or a basic VT (`TERM=dumb` / `TERM=vt100`).
pub fn is_linux_console() -> bool {
    env::var("TERM")
        .map(|t| {
            matches!(
                t.trim().to_ascii_lowercase().as_str(),
                "linux" | "dumb" | "vt100"
            )
        })
        .unwrap_or(false)
}

/// Returns `true` if `rgb` has a bright/light relative luminance ($Y > 0.5$).
pub fn is_rgb_light(rgb: (u8, u8, u8)) -> bool {
    let luma = 2126 * u32::from(rgb.0) + 7152 * u32::from(rgb.1) + 722 * u32::from(rgb.2);
    luma > 1_280_000
}

/// Parses an ANSI `OSC 11` terminal background response (e.g., `\x1b]11;rgb:0808/0909/0909\x07`)
/// into an 8-bit `(r, g, b)` tuple.
#[allow(dead_code)]
pub fn parse_osc11_rgb(response: &str) -> Option<(u8, u8, u8)> {
    let idx = response.find("rgb:")?;
    let after = &response[idx + 4..];
    let end = after
        .find(|c: char| !c.is_ascii_hexdigit() && c != '/')
        .unwrap_or(after.len());
    let mut parts = after[..end].split('/');
    let r = parse_osc_channel(parts.next()?)?;
    let g = parse_osc_channel(parts.next()?)?;
    let b = parse_osc_channel(parts.next()?)?;
    Some((r, g, b))
}

fn parse_osc_channel(hex: &str) -> Option<u8> {
    if hex.is_empty() || hex.len() > 4 {
        return None;
    }
    let raw = u16::from_str_radix(hex, 16).ok()?;
    let scaled = match hex.len() {
        1 => (raw * 17) as u8,
        2 => raw as u8,
        3 => (raw >> 4) as u8,
        4 => (raw >> 8) as u8,
        _ => return None,
    };
    Some(scaled)
}

/// Parses a `$COLORFGBG` environment string (such as `"0;15"` or `"15;default;0"`),
/// returning `Some(true)` for light backgrounds (`7` or `15`) and `Some(false)` for dark backgrounds.
pub fn parse_colorfgbg_light(val: &str) -> Option<bool> {
    let bg_part = val.split(';').next_back()?.trim();
    let code: u8 = bg_part.parse().ok()?;
    Some(matches!(code, 7 | 15))
}

/// Detects whether the host terminal uses a light background via environment hints
/// (`$OMO_APPEARANCE`, `$TERM_BACKGROUND`, `$COLORFGBG`), defaulting to `false` (dark).
pub fn detect_terminal_light_background() -> bool {
    for var in ["OMO_APPEARANCE", "TERM_BACKGROUND"] {
        if let Ok(val) = env::var(var) {
            let norm = val.trim().to_ascii_lowercase();
            if norm == "light" || norm == "lite" {
                return true;
            }
            if norm == "dark" || norm == "raven" {
                return false;
            }
        }
    }
    if let Ok(fgbg) = env::var("COLORFGBG")
        && let Some(is_light) = parse_colorfgbg_light(&fgbg)
    {
        return is_light;
    }
    false
}

/// Returns `true` when `syntax_theme` requests the high-contrast accessibility palette.
pub fn resolve_is_high_contrast(syntax_theme: &str) -> bool {
    matches!(
        syntax_theme.trim().to_ascii_lowercase().as_str(),
        "contrast" | "high-contrast" | "hc" | "contrast-dark" | "contrast-light" | "contrast-lite"
    )
}

/// Resolves whether the editor should use the light appearance palette given `syntax_theme`
/// and an optional explicit `background` RGB override.
pub fn resolve_is_light_mode(syntax_theme: &str, explicit_bg: Option<(u8, u8, u8)>) -> bool {
    let norm = syntax_theme.trim().to_ascii_lowercase();
    match norm.as_str() {
        "light" | "lite" | "contrast-light" | "contrast-lite" => true,
        "dark" | "raven" | "contrast-dark" => false,
        _ => {
            if let Some(bg) = explicit_bg {
                is_rgb_light(bg)
            } else {
                detect_terminal_light_background()
            }
        }
    }
}

/// Visual styling for a rendered character or span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellStyle {
    pub fg: Option<(u8, u8, u8)>,
    pub bg: Option<(u8, u8, u8)>,
    pub reverse: bool,
}

/// A contiguous visual slice of text sharing the same [`CellStyle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledSpan {
    pub text: String,
    pub style: CellStyle,
}

/// Parameters for compositing a buffer row into visual [`StyledSpan`]s.
pub struct RowRenderContext<'a> {
    pub row: &'a Row,
    pub file_row: usize,
    pub col_offset: usize,
    pub max_cols: usize,
    pub syntax_enabled: bool,
    pub syntax_name: &'a str,
    pub selection: Option<Selection>,
    pub search_query: Option<(&'a str, bool)>,
    pub default_fg: Option<(u8, u8, u8)>,
    pub default_bg: Option<(u8, u8, u8)>,
    pub selection_bg: Option<(u8, u8, u8)>,
    pub selection_fg: Option<(u8, u8, u8)>,
}

/// Syntax highlighting engine and display-width-aware visual span compositor.
pub struct Highlighter {
    syntax_set: SyntaxSet,
    theme_set: ThemeSet,
    active_theme: Option<String>,
    is_light: bool,
    is_contrast: bool,
}

impl Default for Highlighter {
    fn default() -> Self {
        Self::new("auto")
    }
}

impl Highlighter {
    /// Initializes the syntax and theme sets for `theme_name` (`"auto"`, `"dark"`/`"raven"`,
    /// `"light"`/`"lite"`, `"contrast"`, or `"none"`).
    pub fn new(theme_name: &str) -> Self {
        Self::with_background(theme_name, None)
    }

    /// Initializes the syntax and theme sets, using `explicit_bg` (if present) when resolving `"auto"` or `"contrast"`.
    pub fn with_background(theme_name: &str, explicit_bg: Option<(u8, u8, u8)>) -> Self {
        let syntax_set = SyntaxSet::load_defaults_newlines();
        let mut theme_set = ThemeSet::load_defaults();
        if let Ok(dark_theme) = ThemeSet::load_from_reader(&mut Cursor::new(DARK_TMTHEME_XML)) {
            theme_set
                .themes
                .insert("dark".to_string(), dark_theme.clone());
            theme_set.themes.insert("raven".to_string(), dark_theme);
        }
        if let Ok(light_theme) = ThemeSet::load_from_reader(&mut Cursor::new(LIGHT_TMTHEME_XML)) {
            theme_set
                .themes
                .insert("light".to_string(), light_theme.clone());
            theme_set.themes.insert("lite".to_string(), light_theme);
        }
        if let Ok(contrast_dark) =
            ThemeSet::load_from_reader(&mut Cursor::new(CONTRAST_DARK_TMTHEME_XML))
        {
            theme_set
                .themes
                .insert("contrast-dark".to_string(), contrast_dark);
        }
        if let Ok(contrast_light) =
            ThemeSet::load_from_reader(&mut Cursor::new(CONTRAST_LIGHT_TMTHEME_XML))
        {
            theme_set
                .themes
                .insert("contrast-light".to_string(), contrast_light);
        }

        let is_light = resolve_is_light_mode(theme_name, explicit_bg);
        let is_contrast = resolve_is_high_contrast(theme_name);
        let trimmed = theme_name.trim();
        let norm = trimmed.to_ascii_lowercase();

        let active_theme = match norm.as_str() {
            "none" => None,
            _ if is_contrast => Some(
                if is_light {
                    "contrast-light"
                } else {
                    "contrast-dark"
                }
                .to_string(),
            ),
            "auto" | "" => Some(if is_light { "light" } else { "dark" }.to_string()),
            "dark" | "raven" => Some("dark".to_string()),
            "light" | "lite" => Some("light".to_string()),
            _ if theme_set.themes.contains_key(trimmed) => Some(trimmed.to_string()),
            _ => Some(if is_light { "light" } else { "dark" }.to_string()),
        };

        Self {
            syntax_set,
            theme_set,
            active_theme,
            is_light,
            is_contrast,
        }
    }

    /// Returns `true` when syntax token highlighting is active (`syntax_theme != "none"`).
    pub fn is_enabled(&self) -> bool {
        self.active_theme.is_some()
    }

    /// Returns `true` when the active theme is configured for a light terminal background.
    #[allow(dead_code)]
    pub fn is_light(&self) -> bool {
        self.is_light
    }

    /// Returns `true` when the high-contrast accessibility palette is active.
    pub fn is_contrast(&self) -> bool {
        self.is_contrast
    }

    fn current_theme(&self) -> &Theme {
        if let Some(name) = &self.active_theme
            && let Some(t) = self.theme_set.themes.get(name)
        {
            return t;
        }
        let fallback = if self.is_light { "light" } else { "dark" };
        self.theme_set
            .themes
            .get(fallback)
            .or_else(|| self.theme_set.themes.get("base16-ocean.dark"))
            .expect("default themes always contain at least one theme")
    }

    /// Detects the human-readable syntax name for `filename` and/or `first_line`.
    pub fn detect_syntax_name(&self, filename: Option<&str>, first_line: Option<&str>) -> String {
        if let Some(name) = filename {
            let path = Path::new(name);
            let base = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();

            if ext == "toml" || base == "cargo.lock" {
                return "TOML".to_string();
            }
            if (base == "justfile" || base == "makefile" || base == "gnumakefile" || ext == "mk")
                && let Some(syn) = self.syntax_set.find_syntax_by_name("Makefile")
            {
                return syn.name.clone();
            }
            if matches!(ext.as_str(), "ts" | "tsx" | "jsx" | "mjs" | "cjs")
                && let Some(syn) = self.syntax_set.find_syntax_by_extension("js")
            {
                return syn.name.clone();
            }
            if ext == "jsonc"
                && let Some(syn) = self.syntax_set.find_syntax_by_extension("json")
            {
                return syn.name.clone();
            }
            if ext == "zsh"
                && let Some(syn) = self.syntax_set.find_syntax_by_extension("sh")
            {
                return syn.name.clone();
            }

            if !ext.is_empty()
                && let Some(syn) = self.syntax_set.find_syntax_by_extension(&ext)
            {
                return syn.name.clone();
            }
            if !base.is_empty()
                && let Some(syn) = self.syntax_set.find_syntax_by_extension(&base)
            {
                return syn.name.clone();
            }
        }

        if let Some(line) = first_line
            && let Some(syn) = self.syntax_set.find_syntax_by_first_line(line)
        {
            return syn.name.clone();
        }

        "Plain Text".to_string()
    }

    fn find_syntax_ref(&self, syntax_name: &str) -> Option<&SyntaxReference> {
        if syntax_name == "Plain Text" || syntax_name == "TOML" {
            return None;
        }
        self.syntax_set.find_syntax_by_name(syntax_name)
    }

    fn highlight_toml_line(&self, line: &str) -> Vec<Option<(u8, u8, u8)>> {
        let chars: Vec<char> = line.chars().collect();
        let mut colors = vec![None; chars.len()];
        let (comment_color, header_color, key_color, string_color, number_color, bool_color) =
            if self.is_contrast && self.is_light {
                (
                    Some((74, 74, 74)),
                    Some((122, 0, 122)),
                    Some((122, 0, 122)),
                    Some((0, 90, 0)),
                    Some((0, 45, 179)),
                    Some((0, 0, 168)),
                )
            } else if self.is_contrast {
                (
                    Some((176, 182, 194)),
                    Some((255, 225, 77)),
                    Some((255, 117, 230)),
                    Some((94, 255, 142)),
                    Some((0, 240, 255)),
                    Some((255, 158, 59)),
                )
            } else if self.is_light {
                (
                    Some((140, 140, 140)),
                    Some((135, 16, 148)),
                    Some((135, 16, 148)),
                    Some((6, 125, 23)),
                    Some((23, 80, 235)),
                    Some((0, 51, 179)),
                )
            } else {
                (
                    Some((122, 126, 133)),
                    Some((213, 183, 120)),
                    Some((199, 125, 187)),
                    Some((106, 171, 115)),
                    Some((42, 172, 184)),
                    Some((207, 142, 109)),
                )
            };

        let trimmed_start = chars
            .iter()
            .position(|c| !c.is_whitespace())
            .unwrap_or(chars.len());
        if trimmed_start >= chars.len() {
            return colors;
        }
        if chars[trimmed_start] == '#' {
            for slot in &mut colors[trimmed_start..] {
                *slot = comment_color;
            }
            return colors;
        }
        if chars[trimmed_start] == '[' {
            for (idx, &ch) in chars.iter().enumerate().skip(trimmed_start) {
                if ch == '#' {
                    for slot in &mut colors[idx..] {
                        *slot = comment_color;
                    }
                    break;
                }
                colors[idx] = header_color;
            }
            return colors;
        }

        let mut in_single = false;
        let mut in_double = false;
        let mut escape = false;
        let mut expecting_key = true;
        let mut brace_depth = 0usize;
        let mut bracket_depth = 0usize;

        let mut i = trimmed_start;
        while i < chars.len() {
            let c = chars[i];
            if escape {
                colors[i] = if expecting_key {
                    key_color
                } else {
                    string_color
                };
                escape = false;
                i += 1;
                continue;
            }
            if in_double && c == '\\' {
                colors[i] = if expecting_key {
                    key_color
                } else {
                    string_color
                };
                escape = true;
                i += 1;
                continue;
            }
            if c == '\'' && !in_double {
                in_single = !in_single;
                colors[i] = if expecting_key {
                    key_color
                } else {
                    string_color
                };
                i += 1;
                continue;
            }
            if c == '"' && !in_single {
                in_double = !in_double;
                colors[i] = if expecting_key {
                    key_color
                } else {
                    string_color
                };
                i += 1;
                continue;
            }
            if in_single || in_double {
                colors[i] = if expecting_key {
                    key_color
                } else {
                    string_color
                };
                i += 1;
                continue;
            }
            if c == '#' {
                for slot in &mut colors[i..] {
                    *slot = comment_color;
                }
                break;
            }
            if c == '=' {
                expecting_key = false;
                i += 1;
                continue;
            }
            if c == '{' {
                brace_depth += 1;
                expecting_key = true;
                i += 1;
                continue;
            }
            if c == '}' {
                brace_depth = brace_depth.saturating_sub(1);
                expecting_key = false;
                i += 1;
                continue;
            }
            if c == '[' {
                bracket_depth += 1;
                expecting_key = false;
                i += 1;
                continue;
            }
            if c == ']' {
                bracket_depth = bracket_depth.saturating_sub(1);
                i += 1;
                continue;
            }
            if c == ',' {
                if brace_depth > 0 && bracket_depth == 0 {
                    expecting_key = true;
                }
                i += 1;
                continue;
            }
            if c.is_whitespace() {
                i += 1;
                continue;
            }
            if expecting_key {
                colors[i] = key_color;
                i += 1;
                continue;
            }

            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '.' | ':') {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_ascii_alphanumeric()
                        || matches!(chars[i], '_' | '-' | '+' | '.' | ':'))
                {
                    i += 1;
                }
                let token: String = chars[start..i].iter().collect();
                let token_color = if token == "true" || token == "false" {
                    bool_color
                } else if chars[start].is_ascii_digit()
                    || (matches!(chars[start], '+' | '-')
                        && i > start + 1
                        && chars[start + 1].is_ascii_digit())
                {
                    number_color
                } else {
                    None
                };
                if let Some(col) = token_color {
                    for slot in &mut colors[start..i] {
                        *slot = Some(col);
                    }
                }
                continue;
            }

            i += 1;
        }

        colors
    }

    /// Computes per-logical-character RGB foreground colors for `line` under `syntax_name`.
    pub fn highlight_line_tokens(
        &self,
        syntax_name: &str,
        line: &str,
    ) -> Vec<Option<(u8, u8, u8)>> {
        if !self.is_enabled() || line.is_empty() || syntax_name == "Plain Text" {
            return vec![None; line.chars().count()];
        }
        if syntax_name == "TOML" {
            return self.highlight_toml_line(line);
        }
        let Some(syntax) = self.find_syntax_ref(syntax_name) else {
            return vec![None; line.chars().count()];
        };

        let mut hl = HighlightLines::new(syntax, self.current_theme());
        let Ok(ranges) = hl.highlight_line(line, &self.syntax_set) else {
            return vec![None; line.chars().count()];
        };

        let mut out = Vec::with_capacity(line.chars().count());
        for (style, token_str) in ranges {
            let fg = Some((style.foreground.r, style.foreground.g, style.foreground.b));
            for _ in token_str.chars() {
                out.push(fg);
            }
        }
        out
    }

    /// Composites syntax token colors, search match highlights, and active selection ranges
    /// into display-width-clipped [`StyledSpan`]s for `[col_offset..col_offset + max_cols]`.
    pub fn compose_row_spans(&self, ctx: &RowRenderContext<'_>) -> Vec<StyledSpan> {
        if ctx.max_cols == 0 || ctx.row.len == 0 {
            return Vec::new();
        }

        let raw_text = ctx.row.text();
        let token_fgs =
            if self.is_enabled() && ctx.syntax_enabled && ctx.syntax_name != "Plain Text" {
                self.highlight_line_tokens(ctx.syntax_name, &raw_text)
            } else {
                vec![None; ctx.row.len]
            };

        let mut in_search_match = vec![false; ctx.row.len];
        if let Some((query, case_sensitive)) = ctx.search_query
            && !query.is_empty()
        {
            let qlen = query.chars().count();
            for start_cx in ctx.row.find_matches_with_case(query, case_sensitive) {
                for m_slot in in_search_match.iter_mut().skip(start_cx).take(qlen) {
                    *m_slot = true;
                }
            }
        }

        let (search_bg, search_fg) = if self.is_light {
            (SEARCH_MATCH_BG_LIGHT, SEARCH_MATCH_FG_LIGHT)
        } else {
            (SEARCH_MATCH_BG_DARK, SEARCH_MATCH_FG_DARK)
        };

        let end_col = ctx.col_offset.saturating_add(ctx.max_cols);
        let tab_w = ctx.row.tab_width.max(1);
        let mut rx = 0usize;
        let mut spans: Vec<StyledSpan> = Vec::new();

        let push_styled_char = |spans: &mut Vec<StyledSpan>, ch: char, style: CellStyle| {
            if let Some(last) = spans.last_mut()
                && last.style == style
            {
                last.text.push(ch);
            } else {
                let mut s = String::new();
                s.push(ch);
                spans.push(StyledSpan { text: s, style });
            }
        };

        for (cx, c) in raw_text.chars().enumerate() {
            let is_selected = ctx
                .selection
                .is_some_and(|sel| sel.contains(ctx.file_row, cx));
            let is_search = in_search_match.get(cx).copied().unwrap_or(false);
            let token_fg = token_fgs.get(cx).copied().flatten();

            let style = if is_selected {
                if let Some(sel_bg) = ctx.selection_bg {
                    CellStyle {
                        fg: ctx.selection_fg.or(token_fg).or(ctx.default_fg),
                        bg: Some(sel_bg),
                        reverse: false,
                    }
                } else {
                    CellStyle {
                        fg: ctx.selection_fg.or(token_fg).or(ctx.default_fg),
                        bg: ctx.default_bg,
                        reverse: true,
                    }
                }
            } else if is_search {
                CellStyle {
                    fg: Some(search_fg),
                    bg: Some(search_bg),
                    reverse: false,
                }
            } else {
                CellStyle {
                    fg: token_fg.or(ctx.default_fg),
                    bg: ctx.default_bg,
                    reverse: false,
                }
            };

            if c == '\t' {
                let spaces = tab_w - (rx % tab_w);
                for _ in 0..spaces {
                    let next_rx = rx + 1;
                    if next_rx > ctx.col_offset && next_rx <= end_col {
                        push_styled_char(&mut spans, ' ', style);
                    }
                    rx = next_rx;
                    if rx >= end_col {
                        break;
                    }
                }
            } else {
                let safe = sanitize_render_char(c);
                let w = char_display_width(safe);
                let next_rx = rx + w;
                if next_rx <= ctx.col_offset {
                    rx = next_rx;
                    continue;
                }
                if rx < ctx.col_offset {
                    let visible_part = next_rx - ctx.col_offset;
                    for _ in 0..visible_part.min(ctx.max_cols) {
                        push_styled_char(&mut spans, ' ', style);
                    }
                    rx = next_rx;
                    continue;
                }
                if next_rx > end_col {
                    break;
                }
                push_styled_char(&mut spans, safe, style);
                rx = next_rx;
            }

            if rx >= end_col {
                break;
            }
        }

        spans
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::{Position, Row};

    #[test]
    fn detects_syntax_for_common_filenames_and_shebangs() {
        let hl = Highlighter::default();
        assert_eq!(hl.detect_syntax_name(Some("src/main.rs"), None), "Rust");
        assert_eq!(hl.detect_syntax_name(Some("Cargo.toml"), None), "TOML");
        assert_eq!(hl.detect_syntax_name(Some("script.py"), None), "Python");
        assert_eq!(
            hl.detect_syntax_name(None, Some("#!/usr/bin/env bash")),
            "Bourne Again Shell (bash)"
        );
        assert_eq!(hl.detect_syntax_name(None, None), "Plain Text");
    }

    #[test]
    fn theme_modes_support_auto_dark_raven_light_lite_and_none() {
        let dark = Highlighter::new("dark");
        assert!(dark.is_enabled());
        assert!(!dark.is_light());

        let raven = Highlighter::new("raven");
        assert!(raven.is_enabled());
        assert!(!raven.is_light());

        let light = Highlighter::new("light");
        assert!(light.is_enabled());
        assert!(light.is_light());

        let lite = Highlighter::new("lite");
        assert!(lite.is_enabled());
        assert!(lite.is_light());

        let none = Highlighter::new("none");
        assert!(!none.is_enabled());
        assert!(
            none.highlight_line_tokens("Rust", "fn main() {}")
                .iter()
                .all(Option::is_none)
        );

        assert_eq!(
            parse_osc11_rgb("\x1b]11;rgb:0808/0909/0909\x07"),
            Some((8, 9, 9))
        );
        assert_eq!(
            parse_osc11_rgb("\x1b]11;rgb:ffff/ffff/ffff\x1b\\"),
            Some((255, 255, 255))
        );
        assert_eq!(parse_colorfgbg_light("0;15"), Some(true));
        assert_eq!(parse_colorfgbg_light("15;0"), Some(false));
    }

    #[test]
    fn highlights_rust_and_toml_tokens_and_composes_selection_with_wide_chars() {
        let hl = Highlighter::new("dark");
        let rust_colors = hl.highlight_line_tokens("Rust", "fn main() { let x = \"hi\"; }");
        // Keywords and strings receive distinct non-None RGB colors
        assert!(rust_colors.iter().any(Option::is_some));

        let toml_colors = hl.highlight_line_tokens("TOML", "tab_width = 4 # comment");
        assert!(toml_colors.iter().any(Option::is_some));

        // Inline table keys (`tab_width`, `expand_tabs`) must be highlighted uniformly as keys,
        // not partially colored as boolean characters
        let inline_toml =
            hl.highlight_line_tokens("TOML", "bash = { tab_width = 4, expand_tabs = true }");
        let tab_width_slice = &inline_toml[9..18];
        assert!(tab_width_slice.iter().all(|&c| c == Some((199, 125, 187))));
        let expand_tabs_slice = &inline_toml[24..35];
        assert!(
            expand_tabs_slice
                .iter()
                .all(|&c| c == Some((199, 125, 187)))
        );
        let true_slice = &inline_toml[38..42];
        assert!(true_slice.iter().all(|&c| c == Some((207, 142, 109))));

        let light_hl = Highlighter::new("light");
        let light_rust = light_hl.highlight_line_tokens("Rust", "fn main() { let x = \"hi\"; }");
        assert!(light_rust.iter().any(Option::is_some));
        assert_ne!(rust_colors, light_rust);

        // Compose spans over a row with tabs and wide emoji '🦀'
        let row = Row::from("\tfn 🦀()");
        let sel = Selection::new(Position::new(0, 1), Position::new(0, 5));
        let ctx = RowRenderContext {
            row: &row,
            file_row: 0,
            col_offset: 0,
            max_cols: 20,
            syntax_enabled: true,
            syntax_name: "Rust",
            selection: Some(sel),
            search_query: None,
            default_fg: Some((188, 190, 196)),
            default_bg: None,
            selection_bg: Some((33, 66, 131)),
            selection_fg: None,
        };
        let spans = hl.compose_row_spans(&ctx);
        let joined: String = spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(joined, "    fn 🦀()");
        assert!(spans.iter().any(|s| s.style.bg == Some((33, 66, 131))));
    }
}
