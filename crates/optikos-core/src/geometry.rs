//! Screen-space geometry primitives and DPI coordinate conversion utilities for
//! `optikos-core`.
//!
//! Defines [`Point`], [`BoundingBox`], and display topology types used to represent both
//! physical virtual-desktop pixels (including negative coordinates for multi-monitor
//! layouts) and DPI-normalized logical points/DIPs.

use std::fmt;

use serde::{Deserialize, Serialize};

/// 2D physical screen coordinate in virtual-desktop pixels relative to the primary
/// display's top-left `(0, 0)` origin.
///
/// Uses signed `i32` components to support negative coordinates for monitors positioned
/// left of or above the primary display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Point {
    /// Horizontal physical coordinate in virtual-desktop pixels.
    pub x: i32,
    /// Vertical physical coordinate in virtual-desktop pixels.
    pub y: i32,
}

impl Point {
    /// Constructs a new [`Point`] from physical `(x, y)` coordinates.
    ///
    /// Const-compatible convenience constructor so callers can initialize screen coordinates
    /// in static or compile-time contexts.
    ///
    /// # Inputs
    /// - `x`: Horizontal physical coordinate in virtual-desktop pixels.
    /// - `y`: Vertical physical coordinate in virtual-desktop pixels.
    ///
    /// # Returns
    /// - A [`Point`] set to `(x, y)`.
    #[must_use]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// Formats a [`Point`] as `(x,y)` without spaces for compact diagnostics and `CompactDsl`
/// output.
///
/// # Inputs
/// - `&self`: The [`Point`] to format.
/// - `f`: Destination [`fmt::Formatter`].
///
/// # Returns
/// - `fmt::Result` propagated from writing to `f`.
impl fmt::Display for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({},{})", self.x, self.y)
    }
}

/// Screen-space bounding rectangle capturing both physical device pixels and
/// DPI-independent logical points/DIPs.
///
/// Stores precomputed click-target center coordinates (`center_x`, `center_y`) alongside
/// the monitor `scale_factor` so downstream actuation and codec layers avoid repeated DPI
/// conversions.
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

    /// Precomputed physical click target center X coordinate.
    pub center_x: i32,
    /// Precomputed physical click target center Y coordinate.
    pub center_y: i32,
}

impl BoundingBox {
    /// Constructs a [`BoundingBox`] from physical virtual-desktop pixels and a display
    /// `scale_factor`, computing logical coordinates and the physical center point.
    ///
    /// Non-positive or non-finite `scale_factor` values safely fall back to `1.0` to avoid
    /// division by zero or `NaN` propagation. Center coordinates are computed with saturating
    /// integer addition.
    ///
    /// # Inputs
    /// - `x`: Physical left edge in virtual-desktop pixels.
    /// - `y`: Physical top edge in virtual-desktop pixels.
    /// - `width`: Physical width in pixels.
    /// - `height`: Physical height in pixels.
    /// - `scale_factor`: Display DPI scale factor (`> 0.0` and finite; otherwise defaults to
    ///   `1.0`).
    ///
    /// # Returns
    /// - A [`BoundingBox`] populated with physical, logical, scale, and center coordinates.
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

    /// Constructs a [`BoundingBox`] from DPI-independent logical points/DIPs and a display
    /// `scale_factor`, rounding physical coordinates to the nearest pixel.
    ///
    /// Non-positive or non-finite `scale_factor` values safely fall back to `1.0`. Negative
    /// logical dimensions are clamped to `0.0` before scaling to unsigned physical `width` and
    /// `height`.
    ///
    /// # Inputs
    /// - `logical_x`: Logical left edge in DIPs / points.
    /// - `logical_y`: Logical top edge in DIPs / points.
    /// - `logical_width`: Logical width in DIPs / points (clamped to `>= 0.0`).
    /// - `logical_height`: Logical height in DIPs / points (clamped to `>= 0.0`).
    /// - `scale_factor`: Display DPI scale factor (`> 0.0` and finite; otherwise defaults to
    ///   `1.0`).
    ///
    /// # Returns
    /// - A [`BoundingBox`] populated with rounded physical, exact logical, scale, and center
    ///   coordinates.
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

    /// Returns `true` if either physical dimension (`width` or `height`) is zero.
    ///
    /// Useful for pruning degenerate or collapsed layout nodes and skipping invalid pointer
    /// synthesis targets.
    ///
    /// # Inputs
    /// - `&self`: The [`BoundingBox`] to inspect.
    ///
    /// # Returns
    /// - `true` when `width == 0 || height == 0`; `false` otherwise.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Returns the physical right edge (`x + width`) in virtual-desktop pixels, saturating on
    /// `i32` overflow.
    ///
    /// Clamps `width` to `i32::MAX` before performing saturating addition with `x`.
    ///
    /// # Inputs
    /// - `&self`: The [`BoundingBox`] to inspect.
    ///
    /// # Returns
    /// - The saturating physical right edge coordinate (`i32`).
    #[must_use]
    pub const fn right(&self) -> i32 {
        let w = if self.width > i32::MAX as u32 {
            i32::MAX
        } else {
            self.width as i32
        };
        self.x.saturating_add(w)
    }

    /// Returns the physical bottom edge (`y + height`) in virtual-desktop pixels, saturating
    /// on `i32` overflow.
    ///
    /// Clamps `height` to `i32::MAX` before performing saturating addition with `y`.
    ///
    /// # Inputs
    /// - `&self`: The [`BoundingBox`] to inspect.
    ///
    /// # Returns
    /// - The saturating physical bottom edge coordinate (`i32`).
    #[must_use]
    pub const fn bottom(&self) -> i32 {
        let h = if self.height > i32::MAX as u32 {
            i32::MAX
        } else {
            self.height as i32
        };
        self.y.saturating_add(h)
    }

    /// Returns the precomputed physical click-target center coordinate as a [`Point`].
    ///
    /// Wraps `self.center_x` and `self.center_y` in a `const fn` constructor without
    /// recomputing midpoint arithmetic. If [`BoundingBox::clamp_center_to_viewport`] has been
    /// called, this returns the clamped visible center instead of the raw geometric midpoint.
    ///
    /// # Inputs
    /// - `&self`: The [`BoundingBox`] to query.
    ///
    /// # Returns
    /// - A [`Point`] at `(self.center_x, self.center_y)`.
    #[must_use]
    pub const fn center(&self) -> Point {
        Point::new(self.center_x, self.center_y)
    }

    /// Returns `true` if physical point `(px, py)` lies within the half-open rectangle
    /// `[x, right) × [y, bottom)`.
    ///
    /// Always returns `false` when `self` is empty (`width == 0` or `height == 0`). Uses
    /// half-open upper bounds so adjacent non-overlapping rectangles do not claim shared
    /// boundary pixels.
    ///
    /// # Inputs
    /// - `&self`: The [`BoundingBox`] to test against.
    /// - `px`: Physical horizontal coordinate in virtual-desktop pixels.
    /// - `py`: Physical vertical coordinate in virtual-desktop pixels.
    ///
    /// # Returns
    /// - `true` when `self` is non-empty and `(px, py)` falls inside `[x, right) × [y, bottom)`.
    #[must_use]
    pub const fn contains_point(&self, px: i32, py: i32) -> bool {
        !self.is_empty()
            && px >= self.x
            && px < self.right()
            && py >= self.y
            && py < self.bottom()
    }

    /// Returns `true` if `self` lies completely inside `container` in physical pixels.
    ///
    /// Returns `false` if either rectangle is empty. Compares left/top edges with `>=` and
    /// saturating right/bottom edges with `<=`, so exact edge alignment counts as contained.
    ///
    /// # Inputs
    /// - `&self`: The inner [`BoundingBox`] to test.
    /// - `container`: The outer [`BoundingBox`] expected to enclose `self`.
    ///
    /// # Returns
    /// - `true` when both rectangles are non-empty and `self` fits completely inside
    ///   `container`; `false` otherwise.
    #[must_use]
    pub const fn is_within(&self, container: &Self) -> bool {
        !self.is_empty()
            && !container.is_empty()
            && self.x >= container.x
            && self.y >= container.y
            && self.right() <= container.right()
            && self.bottom() <= container.bottom()
    }

    /// Computes the visible intersection rectangle between `self` and `viewport`, preserving
    /// `self.scale_factor`.
    ///
    /// Computes overlapping bounds via `max` on left/top and `min` on right/bottom. Returns
    /// `None` if the rectangles are disjoint, touch only along an edge, or produce dimensions
    /// that cannot fit in `u32`.
    ///
    /// # Inputs
    /// - `&self`: The subject [`BoundingBox`].
    /// - `viewport`: The clipping [`BoundingBox`] (for example, a scroll container or monitor
    ///   bounds).
    ///
    /// # Returns
    /// - `Some(BoundingBox)` representing the overlapping region constructed via
    ///   [`BoundingBox::from_physical`], or `None` if there is no positive-area overlap.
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

    /// Updates `center_x` and `center_y` to the midpoint of the visible intersection between
    /// `self` and `viewport` so partially scrolled controls remain clickable.
    ///
    /// When `self` does not overlap `viewport`, leaves `center_x` and `center_y` unchanged.
    ///
    /// # Inputs
    /// - `&mut self`: The [`BoundingBox`] whose click target center should be updated.
    /// - `viewport`: The visible clipping [`BoundingBox`].
    pub fn clamp_center_to_viewport(&mut self, viewport: &Self) {
        if let Some(visible) = self.intersect(viewport) {
            self.center_x = visible.center_x;
            self.center_y = visible.center_y;
        }
    }
}

/// Formats a [`BoundingBox`] as `(x,y,width,height)` in physical virtual-desktop pixels
/// without spaces for compact diagnostics and `CompactDsl` output.
///
/// # Inputs
/// - `&self`: The [`BoundingBox`] to format.
/// - `f`: Destination [`fmt::Formatter`].
///
/// # Returns
/// - `fmt::Result` propagated from writing to `f`.
impl fmt::Display for BoundingBox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({},{},{},{})", self.x, self.y, self.width, self.height)
    }
}

/// Active physical monitor geometry and DPI scaling metadata.
///
/// Reported inside [`crate::driver::PermissionReport::displays`] and snapshot context so
/// callers can map physical virtual-desktop coordinates to individual monitors.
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

/// Unit tests verifying [`BoundingBox`] DPI scaling, center calculation, negative
/// multi-monitor coordinates, and viewport clamping.
#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that [`BoundingBox::from_physical`] accurately computes logical coordinates,
    /// the physical center point, and `Display` formatting at `2.0x` DPI scaling.
    ///
    /// Constructs a box at `(200, 400)` with size `120×40` and `scale_factor = 2.0`, asserting
    /// logical bounds `(100.0, 200.0, 60.0, 20.0)`, center `(260, 420)`, and formatted string
    /// `"(200,400,120,40)"`.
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

    /// Verifies half-open point containment on negative left-monitor coordinates and center
    /// clamping against a clipping viewport.
    ///
    /// Places a `100×40` button at `(-500, 100)` (`x ∈ [-500, -400)`), confirms `(-450, 120)`
    /// is inside while `(-400, 120)` is excluded, clamps it against a viewport spanning
    /// `x ∈ [-460, 0)`, and asserts the clamped center moves to `(-430, 120)`.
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