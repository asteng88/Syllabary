use eframe::egui::{self, Color32};
use modernrust::{Role, ThemePalette, ThemePreset};

/// Theme presets exposed in Syllabary (excluding RCCP brand-specific themes).
pub const AVAILABLE_THEMES: &[ThemePreset] = &[
    ThemePreset::FluentLight,
    ThemePreset::FluentDark,
    ThemePreset::Cosmo,
    ThemePreset::Darkly,
    ThemePreset::Cyborg,
    ThemePreset::Minty,
    ThemePreset::Dracula,
    ThemePreset::ObsidianPaper,
];

/// Falls back to `FluentLight` if a saved preset is not in [`AVAILABLE_THEMES`].
pub fn sanitize_preset(preset: ThemePreset) -> ThemePreset {
    if AVAILABLE_THEMES.contains(&preset) {
        preset
    } else {
        ThemePreset::FluentLight
    }
}

#[derive(Clone)]
pub struct Theme {
    pub preset: ThemePreset,
    pub palette: ThemePalette,
    pub dark: bool,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub workspace: Color32,
    pub chrome: Color32,
    pub toolbar: Color32,
    pub surface_elevated: Color32,
    pub surface_subtle: Color32,
    pub border: Color32,
    pub page_border: Color32,
    pub guide: Color32,
    pub selection: Color32,
    pub find_highlight: Color32,
    pub caret: Color32,
    pub text: Color32,
    pub subtle: Color32,
    pub icon: Color32,
    pub hover: Color32,
    pub active: Color32,
}

impl Theme {
    pub fn from_preset(preset: ThemePreset) -> Self {
        let p = preset.palette();
        let paper_ink = ThemePreset::FluentLight.palette().fg;
        Self {
            preset,
            palette: p,
            dark: p.dark,
            accent: p.primary,
            accent_soft: p.role_subtle_bg(Role::Primary),
            workspace: p.bg,
            chrome: p.surface,
            toolbar: p.surface,
            surface_elevated: p.surface,
            surface_subtle: p.surface_alt,
            border: p.border,
            page_border: p.border_strong,
            guide: p.divider,
            selection: p.primary.gamma_multiply(if p.dark { 0.32 } else { 0.24 }),
            find_highlight: p.warning.gamma_multiply(0.45),
            caret: paper_ink,
            text: p.fg,
            subtle: p.fg_muted,
            icon: p.fg_muted,
            hover: p.surface_hover,
            active: p.surface_active,
        }
    }

    pub fn light() -> Self {
        Self::from_preset(ThemePreset::FluentLight)
    }

    pub fn dark() -> Self {
        Self::from_preset(ThemePreset::FluentDark)
    }

    pub fn apply(&self, ctx: &egui::Context) {
        self.palette.apply_to_egui(ctx);
    }
}
