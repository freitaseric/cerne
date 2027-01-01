//! Colors and shapes, named after the color roles of Material Design 3.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Theme {
    /// Behind everything
    pub surface: u32,
    /// Cards, bars and other areas that stand out
    pub surface_container: u32,
    /// Inside text fields
    pub field: u32,
    pub on_surface: u32,
    pub on_surface_variant: u32,
    pub primary: u32,
    pub on_primary: u32,
    /// Selected and secondary things
    pub secondary_container: u32,
    pub on_secondary_container: u32,
    pub outline: u32,
    pub outline_variant: u32,
    pub error: u32,
    /// Snackbars
    pub inverse_surface: u32,
    pub inverse_on_surface: u32,
    /// Of corners; 0 for square ones
    pub radius: i32,
}

impl Theme {
    /// The colors of the desktop, and the default
    pub const CERNE: Theme = {
        use canvas::color::*;
        Theme {
            surface: PAPER, surface_container: PANEL, field: 0xFFFFFF, on_surface: INK, on_surface_variant: FAINT,
            primary: ACCENT, on_primary: 0xFFFFFF, secondary_container: SELECTED, on_secondary_container: INK,
            outline: LINE, outline_variant: LINE, error: DANGER, inverse_surface: INK, inverse_on_surface: PAPER,
            radius: 8,
        }
    };
    /// Material Design 3, baseline light
    pub const LIGHT: Theme = Theme {
        surface: 0xFEF7FF, surface_container: 0xF3EDF7, field: 0xFFFFFF, on_surface: 0x1D1B20,
        on_surface_variant: 0x49454F, primary: 0x6750A4, on_primary: 0xFFFFFF, secondary_container: 0xE8DEF8,
        on_secondary_container: 0x1D192B, outline: 0x79747E, outline_variant: 0xCAC4D0, error: 0xB3261E,
        inverse_surface: 0x322F35, inverse_on_surface: 0xF5EFF7, radius: 20,
    };
    /// Material Design 3, baseline dark
    pub const DARK: Theme = Theme {
        surface: 0x141218, surface_container: 0x211F26, field: 0x2B2930, on_surface: 0xE6E0E9,
        on_surface_variant: 0xCAC4D0, primary: 0xD0BCFF, on_primary: 0x381E72, secondary_container: 0x4A4458,
        on_secondary_container: 0xE8DEF8, outline: 0x938F99, outline_variant: 0x49454F, error: 0xF2B8B5,
        inverse_surface: 0xE6E0E9, inverse_on_surface: 0x322F35, radius: 20,
    };
}
