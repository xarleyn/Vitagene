//! Editor theme, token palette, design-token colors and localized strings.

use gpui::{FontStyle, FontWeight, Hsla, Pixels, Rgba, SharedString, px, rgb};
use vitagene_genome::OpcodeCategory;
use vitagene_genome_editor::DiagnosticSeverity;

use crate::highlight::HighlightKind;

// Design tokens v0 (docs/06-interface-gpui.md §6.6). No second palette is
// introduced; syntax category colors are derived from these tokens.
/// Window background token `bg`.
pub const TOKEN_BG: u32 = 0x05_09_0F;
/// Panel background token `panel`.
pub const TOKEN_PANEL: u32 = 0x06_0C_14;
/// Alternate panel background token `panel_alt`.
pub const TOKEN_PANEL_ALT: u32 = 0x07_0E_17;
/// Viewport background token (slightly darker than `bg`).
pub const TOKEN_VIEWPORT_BG: u32 = 0x03_07_0D;
/// Border/divider token `line`.
pub const TOKEN_LINE: u32 = 0x18_30_42;
/// Primary accent token `cyan`.
pub const TOKEN_CYAN: u32 = 0x4D_E8_FF;
/// Positive/status token `teal`.
pub const TOKEN_TEAL: u32 = 0x2A_E6_B4;
/// Warning/energy token `amber`.
pub const TOKEN_AMBER: u32 = 0xFF_C8_57;
/// Selection/mutation/replay token `magenta`.
pub const TOKEN_MAGENTA: u32 = 0xFF_5C_D6;
/// Primary text token `text`.
pub const TOKEN_TEXT: u32 = 0xD7_F3_FF;
/// Secondary text token `muted`.
pub const TOKEN_MUTED: u32 = 0x6C_8C_A3;

/// Default base font size in logical pixels (mono 12 px per design tokens).
pub const DEFAULT_FONT_SIZE_PX: f32 = 12.0;
/// Default base line height in logical pixels (1.5 × font size).
pub const DEFAULT_LINE_HEIGHT_PX: f32 = 18.0;
/// Default user UI scale multiplier.
pub const DEFAULT_UI_SCALE: f32 = 1.0;
/// Minimum accepted UI scale multiplier.
pub const MIN_UI_SCALE: f32 = 0.5;
/// Maximum accepted UI scale multiplier.
pub const MAX_UI_SCALE: f32 = 3.0;
/// Default tab expansion width in columns.
pub const DEFAULT_TAB_WIDTH: usize = 4;
/// Minimum tab expansion width in columns.
pub const MIN_TAB_WIDTH: usize = 1;
/// Maximum tab expansion width in columns.
pub const MAX_TAB_WIDTH: usize = 16;
/// Horizontal gutter padding.
pub const DEFAULT_GUTTER_PADDING_X: f32 = 8.0;
/// Gap between the diagnostic marker cell and line digits.
pub const DEFAULT_GUTTER_GLYPH_GAP: f32 = 4.0;
/// Left padding between the gutter border and source text.
pub const DEFAULT_TEXT_PADDING_LEFT: f32 = 8.0;
/// Width of the gutter separator line.
pub const DEFAULT_GUTTER_BORDER_WIDTH: f32 = 1.0;
/// Width of the caret.
pub const DEFAULT_CURSOR_WIDTH: f32 = 2.0;
/// Thickness of diagnostic underlines and focus ring strokes.
pub const DEFAULT_STROKE_WIDTH: f32 = 1.0;
/// Focus ring width token (2 px).
pub const DEFAULT_FOCUS_RING_WIDTH: f32 = 2.0;
/// Inset of the focus ring from the viewport bounds.
pub const DEFAULT_FOCUS_RING_INSET: f32 = 1.0;
/// Length of one dash in the dashed warning underline.
pub const DEFAULT_WARNING_DASH_LENGTH: f32 = 4.0;
/// Gap between dashes in the dashed warning underline.
pub const DEFAULT_WARNING_DASH_GAP: f32 = 2.0;
/// Minimum width of a diagnostic underline (zero-width spans stay visible).
pub const DEFAULT_MIN_DIAGNOSTIC_WIDTH: f32 = 4.0;
/// Alpha applied to the selection background.
pub const SELECTION_BACKGROUND_ALPHA: f32 = 0.28;
/// Alpha applied to the current-line highlight.
pub const CURRENT_LINE_ALPHA: f32 = 0.75;

/// Non-color gutter glyph for error diagnostics.
pub const GLYPH_ERROR: &str = "✕";
/// Non-color gutter glyph for warning diagnostics.
pub const GLYPH_WARNING: &str = "⚠";
/// Non-color gutter glyph for informational/quick-fix markers.
pub const GLYPH_QUICK_FIX: &str = "✎";

fn system_mono_font() -> &'static str {
    if cfg!(target_os = "windows") {
        "Consolas"
    } else if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "monospace"
    }
}

fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    let a: Rgba = a.to_rgb();
    let b: Rgba = b.to_rgb();
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
    .into()
}

/// Foreground and font shape of one token class.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenStyle {
    /// Text color.
    pub color: Hsla,
    /// Font weight.
    pub weight: FontWeight,
    /// Font style (italic for comments).
    pub font_style: FontStyle,
}

impl TokenStyle {
    fn new(color: Hsla, weight: FontWeight, font_style: FontStyle) -> Self {
        Self {
            color,
            weight,
            font_style,
        }
    }
}

/// Token palette: general token classes plus mnemonic category colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenPalette {
    /// Default foreground for unstyled text.
    pub plain: TokenStyle,
    /// Comments (italic muted).
    pub comment: TokenStyle,
    /// Keywords (`GENE`, `END`, `WHEN`, `AND`, ...).
    pub keyword: TokenStyle,
    /// Directives (`CONST`, `NONCODING`, `MUTATOR`, `.word`).
    pub directive: TokenStyle,
    /// Registers.
    pub register: TokenStyle,
    /// Named channels.
    pub channel: TokenStyle,
    /// Named scan channels.
    pub scan_channel: TokenStyle,
    /// Numbers / Q16.16 / hex literals.
    pub number: TokenStyle,
    /// Label definitions.
    pub label: TokenStyle,
    /// Promoter `ACTIVE:<index>` references.
    pub gene_active: TokenStyle,
    /// Generic identifiers.
    pub identifier: TokenStyle,
    /// Punctuation.
    pub punctuation: TokenStyle,
    /// Comparators.
    pub comparator: TokenStyle,
    /// Unknown/invalid tokens.
    pub unknown: TokenStyle,
    /// Mnemonic style for each ISA opcode category.
    pub mnemonics: MnemonicPalette,
}

/// Color/weight per ISA [`OpcodeCategory`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MnemonicPalette {
    /// Arithmetic opcodes (`ADD`, `SUB`, ...).
    pub arithmetic: TokenStyle,
    /// Logic opcodes (`CMP`, `AND`, ...).
    pub logic: TokenStyle,
    /// Control opcodes (`JMP`, `HALT`).
    pub control: TokenStyle,
    /// Memory opcodes (`LOAD`, `STORE`, ...).
    pub memory: TokenStyle,
    /// Perception opcodes (`SENSE`, `SCAN`, `GRADIENT`).
    pub perception: TokenStyle,
    /// Movement opcodes (`MOVE`, `ROTATE`, `THRUST`).
    pub movement: TokenStyle,
    /// Metabolism opcodes (`ABSORB`, `SYNTHESIZE`, `CONVERT`).
    pub metabolism: TokenStyle,
    /// Signal opcodes (`EMIT`, `RECEIVE`).
    pub signal: TokenStyle,
    /// Cooperation opcodes (`ATTACH`, `DETACH`, `TRANSFER`).
    pub cooperation: TokenStyle,
    /// Reproduction opcodes (`REPLICATE`, `DIVIDE`).
    pub reproduction: TokenStyle,
    /// Regulation opcodes (`EXPRESS`, `SILENCE`).
    pub regulation: TokenStyle,
    /// Defense opcodes (`REPAIR`, `REINFORCE`).
    pub defense: TokenStyle,
    /// Attack opcodes (`DIGEST`, `PUNCTURE`).
    pub attack: TokenStyle,
    /// Genetics opcodes (`EXCHANGE`, `INTEGRATE`).
    pub genetics: TokenStyle,
}

impl MnemonicPalette {
    /// Style for an ISA opcode category.
    pub fn style(&self, category: OpcodeCategory) -> TokenStyle {
        match category {
            OpcodeCategory::Arithmetic => self.arithmetic,
            OpcodeCategory::Logic => self.logic,
            OpcodeCategory::Control => self.control,
            OpcodeCategory::Memory => self.memory,
            OpcodeCategory::Perception => self.perception,
            OpcodeCategory::Movement => self.movement,
            OpcodeCategory::Metabolism => self.metabolism,
            OpcodeCategory::Signal => self.signal,
            OpcodeCategory::Cooperation => self.cooperation,
            OpcodeCategory::Reproduction => self.reproduction,
            OpcodeCategory::Regulation => self.regulation,
            OpcodeCategory::Defense => self.defense,
            OpcodeCategory::Attack => self.attack,
            OpcodeCategory::Genetics => self.genetics,
        }
    }
}

impl Default for TokenPalette {
    fn default() -> Self {
        let cyan = color(TOKEN_CYAN);
        let teal = color(TOKEN_TEAL);
        let amber = color(TOKEN_AMBER);
        let magenta = color(TOKEN_MAGENTA);
        let text = color(TOKEN_TEXT);
        let muted = color(TOKEN_MUTED);
        let normal = FontWeight::NORMAL;
        let bold = FontWeight::BOLD;
        let upright = FontStyle::Normal;
        Self {
            plain: TokenStyle::new(text, normal, upright),
            comment: TokenStyle::new(muted, normal, FontStyle::Italic),
            keyword: TokenStyle::new(magenta, bold, upright),
            directive: TokenStyle::new(amber, bold, upright),
            register: TokenStyle::new(cyan, normal, upright),
            channel: TokenStyle::new(teal, normal, upright),
            scan_channel: TokenStyle::new(mix(teal, cyan, 0.5), normal, upright),
            number: TokenStyle::new(amber, normal, upright),
            label: TokenStyle::new(cyan, bold, upright),
            gene_active: TokenStyle::new(magenta, normal, upright),
            identifier: TokenStyle::new(text, normal, upright),
            punctuation: TokenStyle::new(muted, normal, upright),
            comparator: TokenStyle::new(magenta, bold, upright),
            unknown: TokenStyle::new(amber, bold, upright),
            mnemonics: MnemonicPalette {
                arithmetic: TokenStyle::new(cyan, normal, upright),
                logic: TokenStyle::new(teal, normal, upright),
                control: TokenStyle::new(magenta, normal, upright),
                memory: TokenStyle::new(amber, normal, upright),
                perception: TokenStyle::new(mix(cyan, teal, 0.5), normal, upright),
                movement: TokenStyle::new(mix(teal, amber, 0.5), normal, upright),
                metabolism: TokenStyle::new(mix(amber, magenta, 0.5), normal, upright),
                signal: TokenStyle::new(mix(magenta, cyan, 0.5), normal, upright),
                cooperation: TokenStyle::new(mix(cyan, text, 0.25), normal, upright),
                reproduction: TokenStyle::new(mix(magenta, text, 0.25), normal, upright),
                regulation: TokenStyle::new(mix(teal, text, 0.25), normal, upright),
                defense: TokenStyle::new(mix(amber, text, 0.25), normal, upright),
                attack: TokenStyle::new(mix(amber, magenta, 0.75), normal, upright),
                genetics: TokenStyle::new(mix(cyan, magenta, 0.5), normal, upright),
            },
        }
    }
}

/// Underline strategy used for diagnostics.
///
/// GPUI 0.3 supports wavy underlines natively (`UnderlineStyle::wavy`), but has
/// no dashed underline primitive. Warnings therefore paint an honest dashed
/// line out of short quads in the viewport instead of faking a third glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagnosticUnderline {
    /// Wavy underline (error).
    Wavy,
    /// Dashed underline drawn as short quads (warning).
    Dashed,
    /// Solid underline (info/quick-fix).
    Solid,
}

/// Complete presentation theme of the editor viewport.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorTheme {
    /// Viewport background.
    pub background: Hsla,
    /// Gutter background.
    pub gutter_background: Hsla,
    /// Gutter separator line.
    pub gutter_border: Hsla,
    /// Current-line highlight background.
    pub current_line_background: Hsla,
    /// Selection background.
    pub selection_background: Hsla,
    /// Caret color.
    pub cursor_color: Hsla,
    /// Error accent.
    pub error_color: Hsla,
    /// Warning accent.
    pub warning_color: Hsla,
    /// Info/quick-fix accent.
    pub info_color: Hsla,
    /// Focus ring color.
    pub focus_ring_color: Hsla,
    /// Default foreground for whitespace/gaps.
    pub foreground: Hsla,
    /// Gutter line number color.
    pub gutter_foreground: Hsla,
    /// Current-line gutter number color.
    pub gutter_current_foreground: Hsla,
    /// Font family used for source, gutter and markers.
    pub font_family: SharedString,
    /// Base font size at UI scale 1.0.
    pub base_font_size: Pixels,
    /// Base row height at UI scale 1.0.
    pub base_line_height: Pixels,
    /// User UI scale multiplier (clamped to `MIN_UI_SCALE..=MAX_UI_SCALE`).
    pub ui_scale: f32,
    /// Gutter horizontal padding.
    pub gutter_padding_x: Pixels,
    /// Gap between marker cell and line digits.
    pub gutter_glyph_gap: Pixels,
    /// Gap between gutter separator and source text.
    pub text_padding_left: Pixels,
    /// Gutter separator width.
    pub gutter_border_width: Pixels,
    /// Caret width.
    pub cursor_width: Pixels,
    /// Thickness of diagnostic underlines and focus ring.
    pub stroke_width: Pixels,
    /// Focus ring width.
    pub focus_ring_width: Pixels,
    /// Focus ring inset.
    pub focus_ring_inset: Pixels,
    /// Dash length of dashed warning underlines.
    pub warning_dash_length: Pixels,
    /// Gap length of dashed warning underlines.
    pub warning_dash_gap: Pixels,
    /// Minimum visible width of a diagnostic underline.
    pub min_diagnostic_width: Pixels,
    /// Token palette.
    pub tokens: TokenPalette,
}

impl Default for EditorTheme {
    fn default() -> Self {
        Self {
            background: color(TOKEN_VIEWPORT_BG),
            gutter_background: color(TOKEN_PANEL),
            gutter_border: color(TOKEN_LINE),
            current_line_background: color(TOKEN_PANEL_ALT).alpha(CURRENT_LINE_ALPHA),
            selection_background: color(TOKEN_MAGENTA).alpha(SELECTION_BACKGROUND_ALPHA),
            cursor_color: color(TOKEN_CYAN),
            error_color: color(TOKEN_AMBER),
            warning_color: color(TOKEN_AMBER),
            info_color: color(TOKEN_CYAN),
            focus_ring_color: color(TOKEN_CYAN),
            foreground: color(TOKEN_TEXT),
            gutter_foreground: color(TOKEN_MUTED),
            gutter_current_foreground: color(TOKEN_CYAN),
            font_family: SharedString::from(system_mono_font()),
            base_font_size: px(DEFAULT_FONT_SIZE_PX),
            base_line_height: px(DEFAULT_LINE_HEIGHT_PX),
            ui_scale: DEFAULT_UI_SCALE,
            gutter_padding_x: px(DEFAULT_GUTTER_PADDING_X),
            gutter_glyph_gap: px(DEFAULT_GUTTER_GLYPH_GAP),
            text_padding_left: px(DEFAULT_TEXT_PADDING_LEFT),
            gutter_border_width: px(DEFAULT_GUTTER_BORDER_WIDTH),
            cursor_width: px(DEFAULT_CURSOR_WIDTH),
            stroke_width: px(DEFAULT_STROKE_WIDTH),
            focus_ring_width: px(DEFAULT_FOCUS_RING_WIDTH),
            focus_ring_inset: px(DEFAULT_FOCUS_RING_INSET),
            warning_dash_length: px(DEFAULT_WARNING_DASH_LENGTH),
            warning_dash_gap: px(DEFAULT_WARNING_DASH_GAP),
            min_diagnostic_width: px(DEFAULT_MIN_DIAGNOSTIC_WIDTH),
            tokens: TokenPalette::default(),
        }
    }
}

impl EditorTheme {
    /// Effective UI scale clamped to the supported range.
    pub fn effective_ui_scale(&self) -> f32 {
        if self.ui_scale.is_finite() {
            self.ui_scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE)
        } else {
            DEFAULT_UI_SCALE
        }
    }

    /// Effective font size in logical pixels.
    pub fn font_size(&self) -> Pixels {
        self.base_font_size * self.effective_ui_scale()
    }

    /// Effective row height in logical pixels.
    pub fn line_height(&self) -> Pixels {
        self.base_line_height * self.effective_ui_scale()
    }

    /// Style for a highlight kind.
    pub fn token_style(&self, kind: HighlightKind) -> TokenStyle {
        match kind {
            HighlightKind::Comment => self.tokens.comment,
            HighlightKind::Keyword => self.tokens.keyword,
            HighlightKind::Directive => self.tokens.directive,
            HighlightKind::Mnemonic(category) => self.tokens.mnemonics.style(category),
            HighlightKind::Register => self.tokens.register,
            HighlightKind::Channel => self.tokens.channel,
            HighlightKind::ScanChannel => self.tokens.scan_channel,
            HighlightKind::Number => self.tokens.number,
            HighlightKind::Label => self.tokens.label,
            HighlightKind::GeneActive => self.tokens.gene_active,
            HighlightKind::Identifier => self.tokens.identifier,
            HighlightKind::Punctuation => self.tokens.punctuation,
            HighlightKind::Comparator => self.tokens.comparator,
            HighlightKind::Unknown => self.tokens.unknown,
        }
    }

    /// Default style for unstyled spans (whitespace gaps).
    pub fn plain_style(&self) -> TokenStyle {
        self.tokens.plain
    }

    /// Accent color for a diagnostic severity.
    pub fn diagnostic_color(&self, severity: DiagnosticSeverity) -> Hsla {
        match severity {
            DiagnosticSeverity::Error => self.error_color,
            DiagnosticSeverity::Warning => self.warning_color,
            DiagnosticSeverity::Info => self.info_color,
        }
    }

    /// Underline strategy for a diagnostic severity.
    pub fn diagnostic_underline(&self, severity: DiagnosticSeverity) -> DiagnosticUnderline {
        match severity {
            DiagnosticSeverity::Error => DiagnosticUnderline::Wavy,
            DiagnosticSeverity::Warning => DiagnosticUnderline::Dashed,
            DiagnosticSeverity::Info => DiagnosticUnderline::Solid,
        }
    }

    /// Non-color gutter glyph for a diagnostic severity.
    pub fn marker_glyph(&self, severity: DiagnosticSeverity) -> &'static str {
        match severity {
            DiagnosticSeverity::Error => GLYPH_ERROR,
            DiagnosticSeverity::Warning => GLYPH_WARNING,
            DiagnosticSeverity::Info => GLYPH_QUICK_FIX,
        }
    }
}

/// UI language for editor labels and legend strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EditorLanguage {
    /// English labels.
    #[default]
    En,
    /// Russian labels.
    Ru,
}

/// Localized labels for legend/tooltips rendered by host UI around the viewport.
///
/// ISA mnemonics, IDs, registers and units are never translated; only natural
/// language chrome such as legend/tooltip labels uses these strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditorStrings {
    /// Legend heading.
    pub legend_title: &'static str,
    /// Error diagnostic label.
    pub error: &'static str,
    /// Warning diagnostic label.
    pub warning: &'static str,
    /// Quick-fix/info label.
    pub quick_fix: &'static str,
    /// Cursor position label.
    pub cursor_position: &'static str,
}

impl EditorStrings {
    /// Return strings for `language`.
    pub const fn for_language(language: EditorLanguage) -> Self {
        match language {
            EditorLanguage::En => Self {
                legend_title: "Syntax legend",
                error: "Error",
                warning: "Warning",
                quick_fix: "Quick fix",
                cursor_position: "Cursor",
            },
            EditorLanguage::Ru => Self {
                legend_title: "Легенда синтаксиса",
                error: "Ошибка",
                warning: "Предупреждение",
                quick_fix: "Быстрое исправление",
                cursor_position: "Курсор",
            },
        }
    }
}
