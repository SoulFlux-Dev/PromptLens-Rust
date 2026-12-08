//! Scrollbar probe container selection, content insets, and shared scrollbar-mask helpers.
use super::{
    CaptureError, DesktopTopology, FrozenDesktopSnapshot, SCROLLBAR_RIGHT_MASK_PX,
    ScrollCaptureEngine, ScrollingCaptureConfig, VirtualDesktopBounds,
};

/// Clamps the right-edge scrollbar exclusion mask for a slice of `width` pixels.
pub(super) fn clamped_right_scrollbar_mask_px(width: usize, right_mask_px: u32) -> usize {
    (right_mask_px.max(SCROLLBAR_RIGHT_MASK_PX) as usize).min(width.saturating_sub(2))
}

impl ScrollingCaptureConfig {
    /// Validates that `width` leaves at least two content columns after masking the rightmost scrollbar strip.
    pub(super) fn validate_slice_width_for_scrollbar_mask(
        &self,
        width: u32,
    ) -> Result<u32, CaptureError> {
        let right_mask = self.effective_right_scrollbar_mask_px();
        if width <= right_mask + 2 {
            return Err(CaptureError::InvalidDimension(format!(
                "Slice width {width} is too narrow for rightmost {right_mask}px scrollbar mask"
            )));
        }
        Ok(right_mask)
    }
}

impl ScrollCaptureEngine {
    pub(super) fn scrollbar_probe_container(
        snapshot: &FrozenDesktopSnapshot,
        [px, py]: [i32; 2],
        inset_right: bool,
    ) -> (VirtualDesktopBounds, VirtualDesktopBounds, Option<usize>) {
        let vb = &snapshot.virtual_bounds;
        let win_target = DesktopTopology::find_window_capture_target_at_physical_point(
            &snapshot.window_targets,
            px,
            py,
        );
        let (container, target_hwnd_id, is_window_container) = if let Some(t) = win_target {
            (
                VirtualDesktopBounds {
                    min_x: t.visible_bounds.min_x.max(vb.min_x),
                    min_y: t.visible_bounds.min_y.max(vb.min_y),
                    max_x: t.visible_bounds.max_x.min(vb.max_x),
                    max_y: t.visible_bounds.max_y.min(vb.max_y),
                },
                Some(t.hwnd_id),
                true,
            )
        } else if let Some(m) =
            DesktopTopology::find_monitor_at_physical_point(&snapshot.monitors, px, py)
        {
            (
                VirtualDesktopBounds {
                    min_x: m.physical_origin[0].max(vb.min_x),
                    min_y: m.physical_origin[1].max(vb.min_y),
                    max_x: m.physical_origin[0]
                        .saturating_add(m.physical_size[0] as i32)
                        .min(vb.max_x),
                    max_y: m.physical_origin[1]
                        .saturating_add(m.physical_size[1] as i32)
                        .min(vb.max_y),
                },
                None,
                false,
            )
        } else {
            (*vb, None, false)
        };

        let inset_left = if is_window_container && container.width() > 96 { 8 } else { 0 };
        let inset_top = if is_window_container && container.height() > 144 { 36 } else { 0 };
        let inset_bottom = if is_window_container && container.height() > 144 { 8 } else { 0 };

        let c_min_x = container.min_x.saturating_add(inset_left).clamp(vb.min_x, vb.max_x);
        let c_max_x = container
            .max_x
            .saturating_sub(if inset_right { inset_left } else { 0 })
            .clamp(c_min_x, vb.max_x);
        let c_min_y = container.min_y.saturating_add(inset_top).clamp(vb.min_y, vb.max_y);
        let c_max_y = container.max_y.saturating_sub(inset_bottom).clamp(c_min_y, vb.max_y);

        (
            VirtualDesktopBounds { min_x: c_min_x, min_y: c_min_y, max_x: c_max_x, max_y: c_max_y },
            container,
            target_hwnd_id,
        )
    }
}
