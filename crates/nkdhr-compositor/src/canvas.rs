//! Window canvas interaction on one display. The camera is a translation:
//! clients retain their desktop positions when the viewport moves.

use smithay::utils::{Logical, Point, Rectangle};

use crate::windows::{WindowId, WindowStore};

const DRAG_THRESHOLD: f64 = 7.0;
const GRID_SPACING: i32 = 24;
const SNAP_DISTANCE: i32 = 10;
const WINDOW_GAP: f64 = 8.0;

#[derive(Default)]
pub struct Canvas {
    offset: Point<i32, Logical>,
    gesture: Option<Gesture>,
    preview: Option<WindowId>,
}

struct Gesture {
    pointer: Point<f64, Logical>,
    start_offset: Point<i32, Logical>,
    settled_offset: Point<i32, Logical>,
    window: Option<(WindowId, Point<i32, Logical>)>,
    moved: bool,
}

impl Canvas {
    pub fn offset(&self) -> Point<i32, Logical> {
        self.offset
    }

    pub fn preview(&self) -> Option<WindowId> {
        self.preview
    }

    pub fn take_preview(&mut self) -> Option<WindowId> {
        self.preview.take()
    }

    pub fn dragging(&self) -> bool {
        self.gesture.is_some()
    }

    pub fn begin(&mut self, windows: &WindowStore, pointer: Point<f64, Logical>) -> bool {
        if self.dragging() {
            return false;
        }
        let point = pointer + self.offset.to_f64();
        let stack = stack_at(windows, point);
        let candidate = self
            .preview
            .filter(|id| stack.contains(id))
            .or_else(|| stack.first().copied())
            .and_then(|id| Some((id, windows.get(id)?.location()?)));
        self.start(pointer, candidate);
        true
    }

    /// A plain left drag can pan an empty part of the desktop.
    pub fn begin_empty(&mut self, windows: &WindowStore, pointer: Point<f64, Logical>) -> bool {
        let point = pointer + self.offset.to_f64();
        if self.dragging()
            || windows.surface_under_at(pointer, self.offset).is_some()
            || frames(windows).any(|(_, frame)| frame.to_f64().contains(point))
        {
            return false;
        }
        self.start(pointer, None);
        true
    }

    fn start(
        &mut self,
        pointer: Point<f64, Logical>,
        window: Option<(WindowId, Point<i32, Logical>)>,
    ) {
        self.gesture = Some(Gesture {
            pointer,
            start_offset: self.offset,
            settled_offset: self.offset,
            window,
            moved: false,
        });
    }

    pub fn drag(
        &mut self,
        windows: &WindowStore,
        pointer: Point<f64, Logical>,
        viewport: Rectangle<i32, Logical>,
    ) -> Option<(WindowId, Point<i32, Logical>)> {
        let gesture = self.gesture.as_mut()?;
        let delta = pointer - gesture.pointer;
        if !gesture.moved && delta.x.hypot(delta.y) < DRAG_THRESHOLD {
            return None;
        }
        gesture.moved = true;
        self.preview = None;
        if let Some((id, location)) = gesture.window {
            let wanted = (location.to_f64() + delta).to_i32_round();
            return limit_window_move(windows, id, wanted, viewport).map(|position| (id, position));
        }
        let desired = gesture.start_offset.to_f64() - delta;
        let bounds = camera_bounds(windows, viewport);
        let next =
            reachable_point(&bounds, gesture.settled_offset.to_f64(), desired).unwrap_or_default();
        gesture.settled_offset = next.to_i32_round();
        let excess = desired - next;
        self.offset =
            (next + Point::from((resistance(excess.x), resistance(excess.y)))).to_i32_round();
        None
    }

    /// Finish a gesture. A completed window drag returns the snapped
    /// position for the caller to apply through the normal move path.
    /// A click leaves a preview to commit when Super is released.
    pub fn finish(
        &mut self,
        windows: &WindowStore,
        viewport: Rectangle<i32, Logical>,
        reverse: bool,
    ) -> Option<(WindowId, Point<i32, Logical>)> {
        let gesture = self.gesture.take()?;
        self.offset = gesture.settled_offset;
        if gesture.moved {
            let (id, _) = gesture.window?;
            return self
                .snap_move(windows, id, viewport)
                .map(|position| (id, position));
        }
        gesture.window?;
        let stack = stack_at(windows, gesture.pointer + self.offset.to_f64());
        let current = self
            .preview
            .and_then(|id| stack.iter().position(|candidate| *candidate == id))
            .unwrap_or_default();
        let index = if reverse {
            current.saturating_sub(1)
        } else {
            current.saturating_add(1).min(stack.len().saturating_sub(1))
        };
        self.preview = stack.get(index).copied();
        None
    }

    /// Applies the same release snapping to shell gestures and client grabs.
    pub(crate) fn snap_move(
        &self,
        windows: &WindowStore,
        id: WindowId,
        viewport: Rectangle<i32, Logical>,
    ) -> Option<Point<i32, Logical>> {
        let snapped = snap_window(windows, id, translated(viewport, self.offset))?;
        limit_window_move(windows, id, snapped, viewport)
    }

    /// Discards a pending stack selection and any camera overscroll.
    pub fn cancel(&mut self) {
        if let Some(gesture) = self.gesture.take() {
            self.offset = gesture.settled_offset;
        }
        self.preview = None;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Reconcile the view after a window is resized, unmapped or removed.
    pub fn constrain(&mut self, windows: &WindowStore, viewport: Rectangle<i32, Logical>) {
        self.preview = self
            .preview
            .filter(|id| windows.get(*id).is_some_and(|window| window.is_focusable()));
        if !self.dragging() {
            let current = self.offset.to_f64();
            self.offset = frames(windows)
                .map(|(_, frame)| view_range(frame, viewport).clamp(current))
                .min_by(|a, b| {
                    distance_squared(*a, current).total_cmp(&distance_squared(*b, current))
                })
                .unwrap_or_default()
                .to_i32_round();
        }
    }

    /// Places a new client inside the current view and near its centre.
    pub fn initial_location(
        &self,
        windows: &WindowStore,
        geometry: Rectangle<i32, Logical>,
        viewport: Rectangle<i32, Logical>,
    ) -> Point<i32, Logical> {
        let viewport = translated(viewport, self.offset).to_f64();
        let size = geometry.size.to_f64();
        let centre = viewport.loc
            + Point::from((
                ((viewport.size.w - size.w) / 2.0).max(0.0),
                ((viewport.size.h - size.h) / 2.0).max(0.0),
            ));
        let occupied: Vec<_> = frames(windows)
            .map(|(_, frame)| frame.to_f64())
            .filter(|frame| viewport.overlaps(*frame))
            .collect();
        let mut candidates = vec![centre];
        for frame in &occupied {
            let right = frame.loc.x + frame.size.w + WINDOW_GAP;
            let left = frame.loc.x - size.w - WINDOW_GAP;
            let bottom = frame.loc.y + frame.size.h + WINDOW_GAP;
            let top = frame.loc.y - size.h - WINDOW_GAP;
            candidates.extend(
                [
                    (right, centre.y),
                    (left, centre.y),
                    (centre.x, bottom),
                    (centre.x, top),
                    (right, frame.loc.y),
                    (left, frame.loc.y),
                    (frame.loc.x, bottom),
                    (frame.loc.x, top),
                ]
                .map(Point::from),
            );
        }
        let origin = candidates
            .into_iter()
            .filter(|position| {
                let frame = Rectangle::new(*position, size);
                viewport.contains_rect(frame) && occupied.iter().all(|other| !other.overlaps(frame))
            })
            .min_by(|a, b| distance_squared(*a, centre).total_cmp(&distance_squared(*b, centre)))
            .unwrap_or(centre);
        (origin - geometry.loc.to_f64()).to_i32_round()
    }
}

fn frames(
    windows: &WindowStore,
) -> impl DoubleEndedIterator<Item = (WindowId, Rectangle<i32, Logical>)> + '_ {
    windows
        .placed()
        .filter(|window| window.is_focusable())
        .filter_map(|window| Some((window.id(), window.frame()?)))
}

fn stack_at(windows: &WindowStore, point: Point<f64, Logical>) -> Vec<WindowId> {
    frames(windows)
        .rev()
        .filter_map(|(id, frame)| frame.to_f64().contains(point).then_some(id))
        .collect()
}

fn translated(
    mut rectangle: Rectangle<i32, Logical>,
    offset: Point<i32, Logical>,
) -> Rectangle<i32, Logical> {
    rectangle.loc.x = rectangle.loc.x.saturating_add(offset.x);
    rectangle.loc.y = rectangle.loc.y.saturating_add(offset.y);
    rectangle
}

#[derive(Clone, Copy)]
struct Bounds {
    min: Point<f64, Logical>,
    max: Point<f64, Logical>,
}

impl Bounds {
    fn clamp(self, point: Point<f64, Logical>) -> Point<f64, Logical> {
        (
            point.x.clamp(self.min.x, self.max.x),
            point.y.clamp(self.min.y, self.max.y),
        )
            .into()
    }

    fn contains(self, point: Point<f64, Logical>) -> bool {
        self.clamp(point) == point
    }

    fn overlaps(self, other: Self) -> bool {
        self.min.x <= other.max.x
            && other.min.x <= self.max.x
            && self.min.y <= other.max.y
            && other.min.y <= self.max.y
    }

    /// Which part of the segment from `start` to `end` lies in this box,
    /// as a closed interval of factors from zero to one.
    fn intersects_segment(
        self,
        start: Point<f64, Logical>,
        end: Point<f64, Logical>,
    ) -> Option<(f64, f64)> {
        let mut low = 0.0_f64;
        let mut high = 1.0_f64;
        for (start, end, min, max) in [
            (start.x, end.x, self.min.x, self.max.x),
            (start.y, end.y, self.min.y, self.max.y),
        ] {
            let delta = end - start;
            if delta == 0.0 {
                if !(min..=max).contains(&start) {
                    return None;
                }
                continue;
            }
            let first = (min - start) / delta;
            let last = (max - start) / delta;
            low = low.max(first.min(last));
            high = high.min(first.max(last));
        }
        (low <= high).then_some((low, high))
    }
}

/// The offsets where at least half a window (or display-sized part of a
/// larger window) is visible on each axis. This keeps a quarter of its
/// area in view while allowing adjoining ranges to extend the desktop.
fn view_range(frame: Rectangle<i32, Logical>, viewport: Rectangle<i32, Logical>) -> Bounds {
    let frame = frame.to_f64();
    let viewport = viewport.to_f64();
    // Whole-pixel bounds also keep a rounded camera inside its allowed range.
    let minimum_width = (frame.size.w.min(viewport.size.w) / 2.0).ceil();
    let minimum_height = (frame.size.h.min(viewport.size.h) / 2.0).ceil();
    let relative = frame.loc - viewport.loc;
    Bounds {
        min: (
            relative.x + minimum_width - viewport.size.w,
            relative.y + minimum_height - viewport.size.h,
        )
            .into(),
        max: (
            relative.x + frame.size.w - minimum_width,
            relative.y + frame.size.h - minimum_height,
        )
            .into(),
    }
}

fn camera_bounds(windows: &WindowStore, viewport: Rectangle<i32, Logical>) -> Vec<Bounds> {
    frames(windows)
        .map(|(_, frame)| view_range(frame, viewport))
        .collect()
}

fn nearest(bounds: &[Bounds], point: Point<f64, Logical>) -> Option<Point<f64, Logical>> {
    bounds
        .iter()
        .map(|range| range.clamp(point))
        .min_by(|a, b| distance_squared(*a, point).total_cmp(&distance_squared(*b, point)))
}

fn distance_squared(a: Point<f64, Logical>, b: Point<f64, Logical>) -> f64 {
    let delta = a - b;
    delta.x * delta.x + delta.y * delta.y
}

fn reachable_point(
    bounds: &[Bounds],
    current: Point<f64, Logical>,
    desired: Point<f64, Logical>,
) -> Option<Point<f64, Logical>> {
    let start = nearest(bounds, current)?;
    Some(slide_toward(start, desired, |start, end| {
        covered_fraction(bounds, start, end)
    }))
}

fn slide_toward(
    start: Point<f64, Logical>,
    desired: Point<f64, Logical>,
    limit: impl Fn(Point<f64, Logical>, Point<f64, Logical>) -> f64,
) -> Point<f64, Logical> {
    let stop = |start: Point<f64, Logical>, end: Point<f64, Logical>| {
        let factor = limit(start, end);
        let delta = end - start;
        (start.x + delta.x * factor, start.y + delta.y * factor).into()
    };
    let direct: Point<f64, Logical> = stop(start, desired);
    // Permit sliding along either axis after the direct path meets an edge.
    let horizontal = stop(direct, (desired.x, direct.y).into());
    let vertical = stop(direct, (direct.x, desired.y).into());
    if distance_squared(horizontal, desired) <= distance_squared(vertical, desired) {
        horizontal
    } else {
        vertical
    }
}

fn covered_fraction(
    bounds: &[Bounds],
    start: Point<f64, Logical>,
    end: Point<f64, Logical>,
) -> f64 {
    let mut intervals: Vec<_> = bounds
        .iter()
        .filter_map(|range| range.intersects_segment(start, end))
        .collect();
    intervals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut covered = 0.0_f64;
    for (left, right) in intervals {
        if left > covered + 1e-9 {
            break;
        }
        covered = covered.max(right);
    }
    covered
}

fn resistance(excess: f64) -> f64 {
    const EXTENT: f64 = 48.0;
    excess.signum() * EXTENT * (1.0 - EXTENT / (EXTENT + 0.55 * excess.abs()))
}

pub(crate) fn limit_window_move(
    windows: &WindowStore,
    id: WindowId,
    mut desired: Point<i32, Logical>,
    viewport: Rectangle<i32, Logical>,
) -> Option<Point<i32, Logical>> {
    let window = windows.get(id)?;
    let current = window.location()?.to_f64();
    if window.x11_surface().is_some() {
        desired.x = desired.x.clamp(i32::from(i16::MIN), i32::from(i16::MAX));
        desired.y = desired.y.clamp(i32::from(i16::MIN), i32::from(i16::MAX));
    }
    let neighbours = frames(windows)
        .filter(|(other, _)| *other != id)
        .map(|(_, frame)| view_range(frame, viewport))
        .collect();
    let moving = view_range(window.geometry(), viewport);
    Some(connected_move(neighbours, moving, current, desired.to_f64()).to_i32_round())
}

/// A moving window can join another group of windows, but cannot
/// disconnect a group it already joins to the desktop. After temporarily
/// removing it, each connected group contributes a separate constraint.
fn connected_move(
    neighbours: Vec<Bounds>,
    moving: Bounds,
    current: Point<f64, Logical>,
    desired: Point<f64, Logical>,
) -> Point<f64, Logical> {
    if neighbours.is_empty() {
        return desired;
    }
    let mut groups = connected_groups(neighbours);
    // Subtract the moving window's unshifted camera range to find the
    // window locations where it can share a view with each neighbour.
    for group in &mut groups {
        for range in group {
            range.min -= moving.max;
            range.max -= moving.min;
        }
    }
    let attached: Vec<_> = groups
        .iter()
        .filter(|group| group.iter().any(|range| range.contains(current)))
        .collect();
    if attached.is_empty() {
        // A client move or a closed bridge can leave a window isolated.
        // Let it move towards another group without teleporting it.
        let distance = |point| {
            groups
                .iter()
                .filter_map(|group| nearest(group, point))
                .map(|nearest| distance_squared(nearest, point))
                .fold(f64::INFINITY, f64::min)
        };
        return if distance(desired) <= distance(current) {
            desired
        } else {
            current
        };
    }
    slide_toward(current, desired, |start, end| {
        attached
            .iter()
            .map(|group| covered_fraction(group, start, end))
            .fold(1.0, f64::min)
    })
}

fn connected_groups(mut remaining: Vec<Bounds>) -> Vec<Vec<Bounds>> {
    let mut groups = Vec::new();
    while let Some(seed) = remaining.pop() {
        let mut group = vec![seed];
        let mut index = 0;
        while let Some(&range) = group.get(index) {
            for other in (0..remaining.len()).rev() {
                if range.overlaps(remaining[other]) {
                    group.push(remaining.swap_remove(other));
                }
            }
            index += 1;
        }
        groups.push(group);
    }
    groups
}

fn snap_window(
    windows: &WindowStore,
    id: WindowId,
    viewport: Rectangle<i32, Logical>,
) -> Option<Point<i32, Logical>> {
    let window = windows.get(id)?;
    let frame = window.frame()?;
    let mut horizontal = Vec::new();
    let mut vertical = Vec::new();
    for (_, other) in frames(windows).filter(|(other, _)| *other != id) {
        if ranges_near(frame.loc.y, frame.size.h, other.loc.y, other.size.h) {
            horizontal.extend(edges(other.loc.x, other.size.w));
        }
        if ranges_near(frame.loc.x, frame.size.w, other.loc.x, other.size.w) {
            vertical.extend(edges(other.loc.y, other.size.h));
        }
    }
    let delta = Point::from((
        snap_axis(
            frame.loc.x,
            frame.size.w,
            &horizontal,
            edges(viewport.loc.x, viewport.size.w),
        ),
        snap_axis(
            frame.loc.y,
            frame.size.h,
            &vertical,
            edges(viewport.loc.y, viewport.size.h),
        ),
    ));
    Some((window.location()?.to_f64() + delta.to_f64()).to_i32_round())
}

fn edges(start: i32, extent: i32) -> [i32; 2] {
    [start, start.saturating_add(extent)]
}

fn ranges_near(start: i32, extent: i32, other: i32, other_extent: i32) -> bool {
    start
        <= other
            .saturating_add(other_extent)
            .saturating_add(SNAP_DISTANCE)
        && other <= start.saturating_add(extent).saturating_add(SNAP_DISTANCE)
}

fn snap_axis(start: i32, extent: i32, neighbour_edges: &[i32], view_edges: [i32; 2]) -> i32 {
    let offsets = |targets: &[i32]| {
        targets
            .iter()
            .flat_map(|target| edges(start, extent).map(|edge| target.saturating_sub(edge)))
            .filter(|offset| offset.unsigned_abs() <= SNAP_DISTANCE as u32)
            .min_by_key(|offset| offset.unsigned_abs())
    };
    offsets(neighbour_edges)
        .or_else(|| offsets(&view_edges))
        .unwrap_or_else(|| {
            let remainder = start.rem_euclid(GRID_SPACING);
            if remainder <= GRID_SPACING / 2 {
                -remainder
            } else {
                GRID_SPACING - remainder
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (width, height).into())
    }

    #[test]
    fn panning_traverses_contiguous_ranges_and_stops_at_a_gap() {
        let view = rect(0, 0, 600, 400);
        let ranges = [
            view_range(rect(0, 0, 200, 200), view),
            view_range(rect(600, 0, 200, 200), view),
            view_range(rect(1600, 0, 200, 200), view),
        ];
        assert_eq!(
            reachable_point(&ranges, (0.0, 0.0).into(), (600.0, 0.0).into()),
            Some((600.0, 0.0).into())
        );
        assert_eq!(
            reachable_point(&ranges, (0.0, 0.0).into(), (1600.0, 0.0).into()),
            Some((700.0, 0.0).into())
        );
    }

    #[test]
    fn panning_can_slide_along_a_boundary() {
        let bounds = [view_range(rect(0, 0, 200, 200), rect(0, 0, 600, 400))];
        assert_eq!(
            reachable_point(&bounds, (100.0, 0.0).into(), (140.0, 90.0).into()),
            Some((100.0, 90.0).into())
        );
    }

    #[test]
    fn snap_prioritizes_neighbours_and_display_edges_before_the_grid() {
        assert_eq!(snap_axis(23, 80, &[108], [24, 120]), 5);
        assert_eq!(snap_axis(23, 80, &[], [26, 120]), 3);
        assert_eq!(snap_axis(-25, 80, &[], [0, 400]), 1);
    }

    #[test]
    fn moving_a_bridge_keeps_both_sides_connected() {
        let view = rect(0, 0, 600, 400);
        let moving = view_range(rect(0, 0, 200, 100), view);
        let neighbours = || {
            [0, 1000]
                .map(|x| view_range(rect(x, 0, 200, 100), view))
                .to_vec()
        };
        assert_eq!(
            connected_move(
                neighbours(),
                moving,
                (500.0, 0.0).into(),
                (720.0, 0.0).into()
            ),
            (600.0, 0.0).into()
        );
        assert_eq!(
            connected_move(
                neighbours(),
                moving,
                (500.0, 0.0).into(),
                (240.0, 0.0).into()
            ),
            (400.0, 0.0).into()
        );
    }

    #[test]
    fn an_isolated_window_can_approach_its_neighbour_without_jumping() {
        let view = rect(0, 0, 600, 400);
        let moving = view_range(rect(0, 0, 200, 100), view);
        let neighbour = view_range(rect(0, 0, 200, 100), view);
        assert_eq!(
            connected_move(
                vec![neighbour],
                moving,
                (800.0, 0.0).into(),
                (790.0, 0.0).into()
            ),
            (790.0, 0.0).into()
        );
        assert_eq!(
            connected_move(
                vec![neighbour],
                moving,
                (800.0, 0.0).into(),
                (810.0, 0.0).into()
            ),
            (800.0, 0.0).into()
        );
    }
}
