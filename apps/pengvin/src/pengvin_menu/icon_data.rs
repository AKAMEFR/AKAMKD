// AKAMKD in-game pause-menu vector emblem (64x64 viewbox).

pub const VIEWBOX_W: f32 = 64.0_f32;
pub const VIEWBOX_H: f32 = 64.0_f32;
pub const STROKE_MITER_LIMIT: f32 = 8.0_f32;

/// Bold geometric AKAMKD 'A' apex chevron (unfocused outline).
pub const OUTLINE_POLY: &[(f32, f32)] = &[
    (32.0_f32, 5.0_f32),
    (57.0_f32, 58.0_f32),
    (44.5_f32, 58.0_f32),
    (39.0_f32, 45.0_f32),
    (25.0_f32, 45.0_f32),
    (19.5_f32, 58.0_f32),
    (7.0_f32, 58.0_f32),
];

/// Bold geometric AKAMKD 'A' apex chevron (focused solid).
pub const SOLID_POLY: &[(f32, f32)] = &[
    (32.0_f32, 5.0_f32),
    (57.0_f32, 58.0_f32),
    (44.5_f32, 58.0_f32),
    (39.0_f32, 45.0_f32),
    (25.0_f32, 45.0_f32),
    (19.5_f32, 58.0_f32),
    (7.0_f32, 58.0_f32),
];
