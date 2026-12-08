//! Pure scrolling-strip correlation and bounded stitch policy.
use super::*;

struct StripCorrelationRegion {
    min_h: u32,
    strip_h: u32,
    default_anchor_y: u32,
    inner_x_start: u32,
    inner_x_end: u32,
}

/// Correlation result for an inner horizontal anchor strip matched between consecutive scroll slices (`SCROLL-001`).
#[derive(Clone, Debug, PartialEq)]
pub struct AnchorStripMatch {
    /// Top row `y` of the reference anchor strip in the previous slice.
    pub anchor_y_in_prev: u32,
    /// Matched top row `y` of that strip in the next slice (`matched_y_in_next <= anchor_y_in_prev`).
    pub matched_y_in_next: u32,
    /// Vertical pixel displacement `anchor_y_in_prev - matched_y_in_next` (`0` = stationary / end of scroll).
    pub delta_y_px: u32,
    /// Inclusive left X coordinate of the inner correlation strip.
    pub inner_x_start: u32,
    /// Exclusive right X coordinate of the inner correlation strip (`width - right_scrollbar_mask_px`).
    pub inner_x_end: u32,
    /// Height in pixels of the correlated horizontal anchor strip.
    pub strip_height_px: u32,
    /// Mean absolute per-channel RGB difference (`0.0` for an exact pixel match).
    pub mean_abs_diff: f32,
}

/// Reason why a scrolling window stitch session completed or stopped (`SCROLL-001`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StitchTerminationReason {
    CompletedAllSlices,
    EndOfScrollReached,
    NoAnchorCorrelation,
    MaxStitchHeightBounded,
    MaxStitchMemoryBounded,
    MaxSlicesReached,
}

/// Telemetry and verification receipt for a stitched scrolling window capture (`SCROLL-001`).
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollingStitchReceipt {
    pub target_hwnd_id: Option<usize>,
    pub slices_captured: usize,
    pub slices_stitched: usize,
    pub wheel_ticks_dispatched: u32,
    pub rightmost_scrollbar_mask_px: u32,
    pub step_displacements_px: Vec<u32>,
    pub anchor_matches: Vec<AnchorStripMatch>,
    pub initial_slice_size: [u32; 2],
    pub stitched_size: [u32; 2],
    pub stitched_bytes: usize,
    pub max_stitch_height_px: u32,
    pub max_stitch_bytes: usize,
    pub memory_bounded_clamped: bool,
    pub termination_reason: StitchTerminationReason,
}

impl ScrollCaptureEngine {
    /// Computes the effective maximum stitched image height in pixels governed by both `max_stitch_height_px`
    /// and `max_stitch_bytes` (`4` bytes per RGBA pixel).
    pub fn compute_effective_max_stitch_height(
        width: u32,
        max_stitch_height_px: u32,
        max_stitch_bytes: usize,
    ) -> u32 {
        let row_bytes = (width.max(1) as usize).saturating_mul(4).max(4);
        let max_rows_by_memory = (max_stitch_bytes / row_bytes).min(u32::MAX as usize) as u32;
        max_stitch_height_px.min(max_rows_by_memory).max(MIN_SNIP_CROP_DIMENSION)
    }

    /// Computes the mean absolute RGB channel difference between `prev_slice` at `prev_y` and `next_slice`
    /// at `next_y` over `strip_h` rows and inner columns `inner_x_start..inner_x_end`.
    fn compute_strip_mad(
        prev_slice: &ColorImage,
        prev_y: usize,
        next_slice: &ColorImage,
        next_y: usize,
        strip_h: usize,
        inner_x_start: usize,
        inner_x_end: usize,
    ) -> f32 {
        let width = prev_slice.size[0];
        let inner_w = inner_x_end.saturating_sub(inner_x_start);
        if strip_h == 0 || inner_w == 0 {
            return f32::MAX;
        }

        let mut total_abs_diff: u64 = 0;
        for r in 0..strip_h {
            let prev_row = (prev_y + r) * width;
            let next_row = (next_y + r) * width;
            for x in inner_x_start..inner_x_end {
                let p = prev_slice.pixels[prev_row + x];
                let n = next_slice.pixels[next_row + x];
                let dr = (p.r() as i32 - n.r() as i32).unsigned_abs() as u64;
                let dg = (p.g() as i32 - n.g() as i32).unsigned_abs() as u64;
                let db = (p.b() as i32 - n.b() as i32).unsigned_abs() as u64;
                total_abs_diff += dr + dg + db;
            }
        }

        let channel_samples = (strip_h as f64) * (inner_w as f64) * 3.0;
        (total_abs_diff as f64 / channel_samples) as f32
    }

    /// Measures vertical row-to-row contrast energy within a candidate anchor strip `[y .. y + strip_h)`
    /// across `inner_x_start..inner_x_end` so uniform solid-color bands are avoided in favor of textured content.
    fn compute_strip_vertical_energy(
        slice: &ColorImage,
        y: usize,
        strip_h: usize,
        inner_x_start: usize,
        inner_x_end: usize,
    ) -> u64 {
        let width = slice.size[0];
        if strip_h < 2 || inner_x_end <= inner_x_start {
            return 0;
        }
        let mut energy: u64 = 0;
        for r in 1..strip_h {
            let row_above = (y + r - 1) * width;
            let row_curr = (y + r) * width;
            for x in inner_x_start..inner_x_end {
                let a = slice.pixels[row_above + x];
                let b = slice.pixels[row_curr + x];
                energy += (a.r() as i32 - b.r() as i32).unsigned_abs() as u64;
                energy += (a.g() as i32 - b.g() as i32).unsigned_abs() as u64;
                energy += (a.b() as i32 - b.b() as i32).unsigned_abs() as u64;
            }
        }
        energy
    }

    /// Correlates an inner horizontal anchor strip within `inner_x_start..inner_x_end`, automatically
    /// stepping above stationary bottom status bars or sticky footers when `default_anchor_y` is unchanged
    /// while interior bands moved.
    fn correlate_inner_strip_within_x_range(
        prev_slice: &ColorImage,
        next_slice: &ColorImage,
        region: StripCorrelationRegion,
        max_mad_threshold: f32,
        allow_noisy_stationary_fallback: bool,
    ) -> Option<AnchorStripMatch> {
        let StripCorrelationRegion { min_h, strip_h, default_anchor_y, inner_x_start, inner_x_end } =
            region;
        if inner_x_end <= inner_x_start {
            return None;
        }

        // Choose primary anchor_y: default_anchor_y if it has vertical texture, else highest-contrast interior strip.
        let default_energy = ScrollCaptureEngine::compute_strip_vertical_energy(
            prev_slice,
            default_anchor_y as usize,
            strip_h as usize,
            inner_x_start as usize,
            inner_x_end as usize,
        );
        let search_min_y = (min_h / 4).min(default_anchor_y);
        let primary_anchor_y = if default_energy > 0 {
            default_anchor_y
        } else {
            let mut best_y = default_anchor_y;
            let mut max_e = default_energy;
            for cand_y in (search_min_y..=default_anchor_y).rev() {
                let e = ScrollCaptureEngine::compute_strip_vertical_energy(
                    prev_slice,
                    cand_y as usize,
                    strip_h as usize,
                    inner_x_start as usize,
                    inner_x_end as usize,
                );
                if e > max_e {
                    max_e = e;
                    best_y = cand_y;
                }
            }
            best_y
        };

        let stationary_mad = ScrollCaptureEngine::compute_strip_mad(
            prev_slice,
            primary_anchor_y as usize,
            next_slice,
            primary_anchor_y as usize,
            strip_h as usize,
            inner_x_start as usize,
            inner_x_end as usize,
        );
        let upper_check_y = (min_h / 4).min(primary_anchor_y);
        let upper_stationary_mad = ScrollCaptureEngine::compute_strip_mad(
            prev_slice,
            upper_check_y as usize,
            next_slice,
            upper_check_y as usize,
            strip_h as usize,
            inner_x_start as usize,
            inner_x_end as usize,
        );
        let mid_check_y = (min_h / 2).min(primary_anchor_y);
        let mid_stationary_mad = ScrollCaptureEngine::compute_strip_mad(
            prev_slice,
            mid_check_y as usize,
            next_slice,
            mid_check_y as usize,
            strip_h as usize,
            inner_x_start as usize,
            inner_x_end as usize,
        );

        // If bottom, middle, and upper interior strips are all unchanged, the viewport is genuinely stationary (delta_y == 0).
        if stationary_mad <= 0.5 && upper_stationary_mad <= 0.5 && mid_stationary_mad <= 0.5 {
            return Some(AnchorStripMatch {
                anchor_y_in_prev: primary_anchor_y,
                matched_y_in_next: primary_anchor_y,
                delta_y_px: 0,
                inner_x_start,
                inner_x_end,
                strip_height_px: strip_h,
                mean_abs_diff: stationary_mad,
            });
        }

        let find_upward_match = |cand_anchor_y: u32| -> Option<(u32, f32)> {
            if cand_anchor_y == 0 {
                return None;
            }
            let mut best: Option<(u32, f32)> = None;
            for cand_next_y in (0..cand_anchor_y).rev() {
                let mad = ScrollCaptureEngine::compute_strip_mad(
                    prev_slice,
                    cand_anchor_y as usize,
                    next_slice,
                    cand_next_y as usize,
                    strip_h as usize,
                    inner_x_start as usize,
                    inner_x_end as usize,
                );
                let is_better = match best {
                    None => true,
                    Some((_, best_mad)) => mad < best_mad,
                };
                if is_better {
                    best = Some((cand_next_y, mad));
                    if mad == 0.0 {
                        break;
                    }
                }
            }
            best
        };

        // Fast path: if primary_anchor_y itself moved (not sitting on a stationary bottom footer), try correlating it first.
        if stationary_mad > 0.5
            && let Some((matched_y, mad)) = find_upward_match(primary_anchor_y)
            && mad <= max_mad_threshold
        {
            return Some(AnchorStripMatch {
                anchor_y_in_prev: primary_anchor_y,
                matched_y_in_next: matched_y,
                delta_y_px: primary_anchor_y - matched_y,
                inner_x_start,
                inner_x_end,
                strip_height_px: strip_h,
                mean_abs_diff: mad,
            });
        }

        // Sticky-footer / floating-chrome fallback: scan upward through the interior [search_min_y .. default_anchor_y)
        // to find the lowest moving content strip above any stationary bottom status bar or footer.
        let step_y = (strip_h / 3).clamp(2, 8);
        let mut cand_anchor_y = default_anchor_y.saturating_sub(step_y);
        let mut best_interior_match: Option<AnchorStripMatch> = None;

        while cand_anchor_y >= search_min_y && cand_anchor_y > 0 {
            let energy = ScrollCaptureEngine::compute_strip_vertical_energy(
                prev_slice,
                cand_anchor_y as usize,
                strip_h as usize,
                inner_x_start as usize,
                inner_x_end as usize,
            );
            let self_mad = ScrollCaptureEngine::compute_strip_mad(
                prev_slice,
                cand_anchor_y as usize,
                next_slice,
                cand_anchor_y as usize,
                strip_h as usize,
                inner_x_start as usize,
                inner_x_end as usize,
            );

            if energy > 0
                && self_mad > 0.5
                && let Some((matched_y, mad)) = find_upward_match(cand_anchor_y)
            {
                let delta = cand_anchor_y.saturating_sub(matched_y);
                if delta >= 2 && mad <= max_mad_threshold {
                    let candidate = AnchorStripMatch {
                        anchor_y_in_prev: cand_anchor_y,
                        matched_y_in_next: matched_y,
                        delta_y_px: delta,
                        inner_x_start,
                        inner_x_end,
                        strip_height_px: strip_h,
                        mean_abs_diff: mad,
                    };
                    if mad <= 1.0 {
                        return Some(candidate);
                    }
                    let replace = match &best_interior_match {
                        None => true,
                        Some(prev_best) => mad < prev_best.mean_abs_diff,
                    };
                    if replace {
                        best_interior_match = Some(candidate);
                    }
                }
            }

            if cand_anchor_y < search_min_y + step_y {
                break;
            }
            cand_anchor_y -= step_y;
        }

        if best_interior_match.is_some() {
            return best_interior_match;
        }

        if allow_noisy_stationary_fallback
            && stationary_mad <= 2.5_f32.min(max_mad_threshold)
            && upper_stationary_mad <= 2.5_f32.min(max_mad_threshold)
            && mid_stationary_mad <= 2.5_f32.min(max_mad_threshold)
        {
            return Some(AnchorStripMatch {
                anchor_y_in_prev: primary_anchor_y,
                matched_y_in_next: primary_anchor_y,
                delta_y_px: 0,
                inner_x_start,
                inner_x_end,
                strip_height_px: strip_h,
                mean_abs_diff: stationary_mad,
            });
        }

        None
    }

    /// Computes the inner-strip vertical scroll displacement between `prev_slice` and `next_slice`,
    /// masking out the rightmost `>= 20px` scrollbar margin (`SCROLLBAR_RIGHT_MASK_PX`) to prevent
    /// moving scrollbar thumbs from distorting correlation (`SCROLL-001`).
    pub fn compute_inner_strip_displacement(
        prev_slice: &ColorImage,
        next_slice: &ColorImage,
        config: &ScrollingCaptureConfig,
    ) -> Result<Option<AnchorStripMatch>, CaptureError> {
        let prev_w = prev_slice.size[0] as u32;
        let prev_h = prev_slice.size[1] as u32;
        let next_w = next_slice.size[0] as u32;
        let next_h = next_slice.size[1] as u32;

        if prev_w == 0
            || prev_h < MIN_SNIP_CROP_DIMENSION
            || next_w == 0
            || next_h < MIN_SNIP_CROP_DIMENSION
            || prev_w != next_w
            || prev_slice.pixels.len() != (prev_w as usize) * (prev_h as usize)
            || next_slice.pixels.len() != (next_w as usize) * (next_h as usize)
        {
            return Err(CaptureError::InvalidDimension(format!(
                "Scrolling slice dimensions invalid or mismatched: prev={}x{}, next={}x{}",
                prev_w, prev_h, next_w, next_h
            )));
        }

        let right_mask = config.validate_slice_width_for_scrollbar_mask(prev_w)?;

        let inner_x_end = prev_w - right_mask;
        let inner_x_start = config.left_border_mask_px.min(inner_x_end.saturating_sub(2));
        let min_h = prev_h.min(next_h);
        let strip_h = config.anchor_strip_height_px.clamp(4, (min_h / 2).max(4));
        let max_valid_anchor_y = min_h.saturating_sub(strip_h);
        let bottom_offset = config.anchor_bottom_offset_px.min(max_valid_anchor_y);
        let default_anchor_y = max_valid_anchor_y.saturating_sub(bottom_offset);

        let full_match = ScrollCaptureEngine::correlate_inner_strip_within_x_range(
            prev_slice,
            next_slice,
            StripCorrelationRegion { min_h, strip_h, default_anchor_y, inner_x_start, inner_x_end },
            config.max_mad_threshold,
            false,
        );

        // Evaluate content sub-panes whenever `inner_span >= 48` so a stationary left navigation sidebar
        // (or stationary right inspector panel) cannot bias or override the true scroll displacement of the
        // active document pane while still masking the rightmost `>= 20px` scrollbar.
        let inner_span = inner_x_end.saturating_sub(inner_x_start);
        if inner_span >= 48 {
            let right_pane_x_start = inner_x_start + (inner_span * 35) / 100;
            let left_pane_x_end = inner_x_start + (inner_span * 65) / 100;
            let mid_check_y = (min_h / 2).min(default_anchor_y) as usize;

            if right_pane_x_start + 8 <= inner_x_end {
                let left_stationary_mad = ScrollCaptureEngine::compute_strip_mad(
                    prev_slice,
                    mid_check_y,
                    next_slice,
                    mid_check_y,
                    strip_h as usize,
                    inner_x_start as usize,
                    right_pane_x_start as usize,
                );
                let right_stationary_mad = ScrollCaptureEngine::compute_strip_mad(
                    prev_slice,
                    mid_check_y,
                    next_slice,
                    mid_check_y,
                    strip_h as usize,
                    right_pane_x_start as usize,
                    inner_x_end as usize,
                );

                if let Some(rm) = ScrollCaptureEngine::correlate_inner_strip_within_x_range(
                    prev_slice,
                    next_slice,
                    StripCorrelationRegion {
                        min_h,
                        strip_h,
                        default_anchor_y,
                        inner_x_start: right_pane_x_start,
                        inner_x_end,
                    },
                    config.max_mad_threshold,
                    false,
                ) && rm.delta_y_px > 0
                {
                    match &full_match {
                        None => return Ok(Some(rm)),
                        Some(fm) if fm.delta_y_px == 0 => return Ok(Some(rm)),
                        Some(fm) if fm.delta_y_px != rm.delta_y_px => {
                            let fm_right_pane_mad = ScrollCaptureEngine::compute_strip_mad(
                                prev_slice,
                                fm.anchor_y_in_prev as usize,
                                next_slice,
                                fm.matched_y_in_next as usize,
                                strip_h as usize,
                                right_pane_x_start as usize,
                                inner_x_end as usize,
                            );
                            if (left_stationary_mad <= 2.0 && right_stationary_mad > 2.0)
                                || (rm.mean_abs_diff + 0.5 < fm_right_pane_mad)
                            {
                                return Ok(Some(rm));
                            }
                        }
                        _ => {}
                    }
                }
            }

            if inner_x_start + 8 <= left_pane_x_end {
                let left_content_stationary_mad = ScrollCaptureEngine::compute_strip_mad(
                    prev_slice,
                    mid_check_y,
                    next_slice,
                    mid_check_y,
                    strip_h as usize,
                    inner_x_start as usize,
                    left_pane_x_end as usize,
                );
                let right_sidebar_stationary_mad = ScrollCaptureEngine::compute_strip_mad(
                    prev_slice,
                    mid_check_y,
                    next_slice,
                    mid_check_y,
                    strip_h as usize,
                    left_pane_x_end as usize,
                    inner_x_end as usize,
                );

                if right_sidebar_stationary_mad <= 2.0
                    && left_content_stationary_mad > 2.0
                    && let Some(lm) = ScrollCaptureEngine::correlate_inner_strip_within_x_range(
                        prev_slice,
                        next_slice,
                        StripCorrelationRegion {
                            min_h,
                            strip_h,
                            default_anchor_y,
                            inner_x_start,
                            inner_x_end: left_pane_x_end,
                        },
                        config.max_mad_threshold,
                        false,
                    )
                    && lm.delta_y_px > 0
                {
                    match &full_match {
                        None => return Ok(Some(lm)),
                        Some(fm) if fm.delta_y_px == 0 => return Ok(Some(lm)),
                        Some(fm) if fm.delta_y_px != lm.delta_y_px => {
                            let fm_left_pane_mad = ScrollCaptureEngine::compute_strip_mad(
                                prev_slice,
                                fm.anchor_y_in_prev as usize,
                                next_slice,
                                fm.matched_y_in_next as usize,
                                strip_h as usize,
                                inner_x_start as usize,
                                left_pane_x_end as usize,
                            );
                            if lm.mean_abs_diff + 0.5 < fm_left_pane_mad {
                                return Ok(Some(lm));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if full_match.is_some() {
            return Ok(full_match);
        }

        Ok(ScrollCaptureEngine::correlate_inner_strip_within_x_range(
            prev_slice,
            next_slice,
            StripCorrelationRegion { min_h, strip_h, default_anchor_y, inner_x_start, inner_x_end },
            config.max_mad_threshold,
            true,
        ))
    }
}
