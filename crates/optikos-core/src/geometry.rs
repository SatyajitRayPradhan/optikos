use std::fmt;

use serde::{Deserialize, Serialize};

/// 2D physical screen coordinate in virtual-desktop pixels relative to the
/// primary display's top-left `(0, 0)` origin (supports negative coordinates
/// for monitors positioned left of or above the primary display, SPEC §7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    #[must_use]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

impl fmt::Display for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({},{})", self.x, self.y)
    }
}

/// Screen-space bounding rectangle capturing both physical device pixels and
/// DPI-independent logical points/DIPs (SPEC §3.3.C, §7.4).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoundingBox {
    /// Physical left edge in virtual-desktop pixels.
    pub x: i32,
    /// Physical top edge in virtual-desktop pixels.
    pub y: i32,
    /// Physical width in pixels.
    pub width: u32,
    /// Physical height in pixels.
    pub height: u32,

    /// DPI-normalized logical left edge (DIPs / points).
    pub logical_x: f32,
    /// DPI-normalized logical top edge (DIPs / points).
    pub logical_y: f32,
    /// DPI-normalized logical width (DIPs / points).
    pub logical_width: f32,
    /// DPI-normalized logical height (DIPs / points).
    pub logical_height: f32,

    /// Monitor scale factor (`1.0` = 100% / 96 DPI, `2.0` = 200% / Retina).
    pub scale_factor: f32,

    /// Pre-computed physical click target center X coordinate.
    pub center_x: i32,
    /// Pre-computed physical click target center Y coordinate.
    pub center_y: i32,
}

impl BoundingBox {
    /// Constructs a `BoundingBox` from physical virtual-desktop pixels and a
    /// display `scale_factor`, computing logical coordinates and center point.
    #[must_use]
    pub fn from_physical(x: i32, y: i32, width: u32, height: u32, scale_factor: f32) -> Self {
        let safe_scale = if scale_factor > 0.0 && scale_factor.is_finite() {
            scale_factor
        } else {
            1.0
        };
        let inv_scale = 1.0 / safe_scale;

        let half_w = i32::try_from(width / 2).unwrap_or(i32::MAX);
        let half_h = i32::try_from(height / 2).unwrap_or(i32::MAX);

        Self {
            x,
            y,
            width,
            height,
            logical_x: (x as f32) * inv_scale,
            logical_y: (y as f32) * inv_scale,
            logical_width: (width as f32) * inv_scale,
            logical_height: (height as f32) * inv_scale,
            scale_factor: safe_scale,
            center_x: x.saturating_add(half_w),
            center_y: y.saturating_add(half_h),
        }
    }

    /// Constructs a `BoundingBox` from logical points/DIPs and a display `scale_factor`.
    #[must_use]
    pub fn from_logical(
        logical_x: f32,
        logical_y: f32,
        logical_width: f32,
        logical_height: f32,
        scale_factor: f32,
    ) -> Self {
        let safe_scale = if scale_factor > 0.0 && scale_factor.is_finite() {
            scale_factor
        } else {
            1.0
        };

        let x = (logical_x * safe_scale).round() as i32;
        let y = (logical_y * safe_scale).round() as i32;
        let width = (logical_width.max(0.0) * safe_scale).round() as u32;
        let height = (logical_height.max(0.0) * safe_scale).round() as u32;

        let half_w = i32::try_from(width / 2).unwrap_or(i32::MAX);
        let half_h = i32::try_from(height / 2).unwrap_or(i32::MAX);

        Self {
            x,
            y,
            width,
            height,
            logical_x,
            logical_y,
            logical_width,
            logical_height,
            scale_factor: safe_scale,
            center_x: x.saturating_add(half_w),
            center_y: y.saturating_add(half_h),
        }
    }

    /// Returns `true` if either physical dimension is zero.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Returns the physical right edge (`x + width`, saturating on overflow).
    #[must_use]
    pub const fn right(&self) -> i32 {
        let w = if self.width > i32::MAX as u32 {
            i32::MAX
        } else {
            self.width as i32
        };
        self.x.saturating_add(w)
    }

    /// Returns the physical bottom edge (`y + height`, saturating on overflow).
    #[must_use]
    pub const fn bottom(&self) -> i32 {
        let h = if self.height > i32::MAX as u32 {
            i32::MAX
        } else {
            self.height as i32
        };
        self.y.saturating_add(h)
    }

    /// Returns the pre-computed physical click target center point.
    #[must_use]
    pub const fn center(&self) -> Point {
        Point::new(self.center_x, self.center_y)
    }

    /// Returns `true` if physical point `(px, py)` lies within `[x, right) x [y, bottom)`.
    #[must_use]
    pub const fn contains_point(&self, px: i32, py: i32) -> bool {
        !self.is_empty()
            && px >= self.x
            && px < self.right()
            && py >= self.y
            && py < self.bottom()
    }

    /// Returns `true` if `self` lies completely inside `container` in physical pixels.
    #[must_use]
    pub const fn is_within(&self, container: &Self) -> bool {
        !self.is_empty()
            && !container.is_empty()
            && self.x >= container.x
            && self.y >= container.y
            && self.right() <= container.right()
            && self.bottom() <= container.bottom()
    }

    /// Computes the visible intersection rectangle between `self` and `viewport`,
    /// returning `None` if the two rectangles do not overlap.
    #[must_use]
    pub fn intersect(&self, viewport: &Self) -> Option<Self> {
        let left = self.x.max(viewport.x);
        let top = self.y.max(viewport.y);
        let right = self.right().min(viewport.right());
        let bottom = self.bottom().min(viewport.bottom());

        if right <= left || bottom <= top {
            return None;
        }

        let width = u32::try_from(right - left).ok()?;
        let height = u32::try_from(bottom - top).ok()?;
        Some(Self::from_physical(left, top, width, height, self.scale_factor))
    }

    /// Updates `center_x` and `center_y` to the center of the visible intersection
    /// with `viewport` so partially scrolled controls remain clickable (SPEC §3.3.C).
    pub fn clamp_center_to_viewport(&mut self, viewport: &Self) {
        if let Some(visible) = self.intersect(viewport) {
            self.center_x = visible.center_x;
            self.center_y = visible.center_y;
        }
    }
}

impl fmt::Display for BoundingBox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({},{},{},{})", self.x, self.y, self.width, self.height)
    }
}

/// Active physical monitor geometry and DPI scaling metadata (SPEC §3.4.A, §7.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayInfo {
    /// OS-assigned display identifier.
    pub id: String,
    /// Virtual-desktop physical and logical bounds of this monitor.
    pub bounds: BoundingBox,
    /// Effective display DPI scale factor (`1.0` = 100%, `1.5` = 150%, `2.0` = 200%).
    pub scale_factor: f32,
    /// `true` if this is the OS primary display containing `(0, 0)`.
    pub is_primary: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_to_logical_and_center_calculation() {
        let box_200 = BoundingBox::from_physical(200, 400, 120, 40, 2.0);
        assert_eq!(box_200.logical_x, 100.0);
        assert_eq!(box_200.logical_y, 200.0);
        assert_eq!(box_200.logical_width, 60.0);
        assert_eq!(box_200.logical_height, 20.0);
        assert_eq!(box_200.center(), Point::new(260, 420));
        assert_eq!(box_200.to_string(), "(200,400,120,40)");
    }

    #[test]
    fn negative_coordinates_and_viewport_clamping() {
        let left_monitor_btn = BoundingBox::from_physical(-500, 100, 100, 40, 1.0);
        assert!(left_monitor_btn.contains_point(-450, 120));
        assert!(!left_monitor_btn.contains_point(-400, 120));

        let viewport = BoundingBox::from_physical(-460, 0, 460, 1080, 1.0);
        let mut clamped = left_monitor_btn;
        clamped.clamp_center_to_viewport(&viewport);
        // Visible slice is [-460, -400] -> width 60 -> center -430
        assert_eq!(clamped.center(), Point::new(-430, 120));
    }
}