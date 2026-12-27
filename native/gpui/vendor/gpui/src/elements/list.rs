//! A list element that can be used to render a large number of differently sized elements
//! efficiently. Clients of this API need to ensure that elements outside of the scrolled
//! area do not change their height for this element to function correctly. If your elements
//! do change height, notify the list element via [`ListState::splice`] or [`ListState::reset`].
//! In order to minimize re-renders, this element's state is stored intrusively
//! on your own views, so that your code can coordinate directly with the list element's cached state.
//!
//! If all of your elements are the same height, see [`crate::UniformList`] for a simpler API

use crate::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, DispatchPhase, Edges, Element, EntityId,
    FocusHandle, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement,
    Overflow, Pixels, Point, ScrollWheelEvent, Size, Style, StyleRefinement, Styled,
    Window, point, px, size,
};
use collections::VecDeque;
use refineable::Refineable as _;
use std::{cell::RefCell, ops::Range, rc::Rc};
use sum_tree::{Bias, Dimensions, SumTree};

type RenderItemFn = dyn FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static;

/// Construct a new list element
pub fn list(
    state: ListState,
    render_item: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> List {
    List {
        state,
        render_item: Box::new(render_item),
        style: StyleRefinement::default(),
        sizing_behavior: ListSizingBehavior::default(),
    }
}

/// A list element
pub struct List {
    state: ListState,
    render_item: Box<RenderItemFn>,
    style: StyleRefinement,
    sizing_behavior: ListSizingBehavior,
}

impl List {
    /// Set the sizing behavior for the list.
    pub fn with_sizing_behavior(mut self, behavior: ListSizingBehavior) -> Self {
        self.sizing_behavior = behavior;
        self
    }
}

/// The list state that views must hold on behalf of the list element.
#[derive(Clone)]
pub struct ListState(Rc<RefCell<StateInner>>);

impl std::fmt::Debug for ListState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ListState")
    }
}

struct StateInner {
    last_layout_bounds: Option<Bounds<Pixels>>,
    last_padding: Option<Edges<Pixels>>,
    items: SumTree<ListItem>,
    logical_scroll_top: Option<ListOffset>,
    alignment: ListAlignment,
    overdraw: Pixels,
    reset: bool,
    #[allow(clippy::type_complexity)]
    scroll_handler: Option<Box<dyn FnMut(&ListScrollEvent, &mut Window, &mut App)>>,
    scrollbar_drag_start_height: Option<Pixels>,
    measuring_behavior: ListMeasuringBehavior,
    short_at_top: bool,
}

/// Whether the list is scrolling from top to bottom or bottom to top.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListAlignment {
    /// The list is scrolling from top to bottom, like most lists.
    Top,
    /// The list is scrolling from bottom to top, like a chat log.
    Bottom,
}

/// A scroll event that has been converted to be in terms of the list's items.
pub struct ListScrollEvent {
    /// The range of items currently visible in the list, after applying the scroll event.
    pub visible_range: Range<usize>,

    /// The number of items that are currently visible in the list, after applying the scroll event.
    pub count: usize,

    /// Whether the list has been scrolled.
    pub is_scrolled: bool,
}

/// The sizing behavior to apply during layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ListSizingBehavior {
    /// The list should calculate its size based on the size of its items.
    Infer,
    /// The list should not calculate a fixed size.
    #[default]
    Auto,
}

/// The measuring behavior to apply during layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ListMeasuringBehavior {
    /// Measure all items in the list.
    /// Note: This can be expensive for the first frame in a large list.
    Measure(bool),
    /// Only measure visible items
    #[default]
    Visible,
}

impl ListMeasuringBehavior {
    fn reset(&mut self) {
        match self {
            ListMeasuringBehavior::Measure(has_measured) => *has_measured = false,
            ListMeasuringBehavior::Visible => {}
        }
    }
}

/// The horizontal sizing behavior to apply during layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ListHorizontalSizingBehavior {
    /// List items' width can never exceed the width of the list.
    #[default]
    FitList,
    /// List items' width may go over the width of the list, if any item is wider.
    Unconstrained,
}

struct LayoutItemsResponse {
    max_item_width: Pixels,
    scroll_top: ListOffset,
    item_layouts: VecDeque<ItemLayout>,
}

struct ItemLayout {
    index: usize,
    element: AnyElement,
    size: Size<Pixels>,
}

/// Frame state used by the [List] element after layout.
pub struct ListPrepaintState {
    hitbox: Hitbox,
    layout: LayoutItemsResponse,
}

#[derive(Clone)]
enum ListItem {
    Unmeasured {
        focus_handle: Option<FocusHandle>,
        /// Prior measured height carried across in-place splices so streaming updates never collapse scroll range.
        estimated_height: Pixels,
    },
    Measured {
        size: Size<Pixels>,
        focus_handle: Option<FocusHandle>,
    },
}

impl ListItem {
    fn size(&self) -> Option<Size<Pixels>> {
        if let ListItem::Measured { size, .. } = self {
            Some(*size)
        } else {
            None
        }
    }

    fn height_or_estimate(&self) -> Pixels {
        match self {
            ListItem::Measured { size, .. } => size.height,
            ListItem::Unmeasured { estimated_height, .. } => *estimated_height,
        }
    }

    fn focus_handle(&self) -> Option<FocusHandle> {
        match self {
            ListItem::Unmeasured { focus_handle, .. } | ListItem::Measured { focus_handle, .. } => {
                focus_handle.clone()
            }
        }
    }

    fn contains_focused(&self, window: &Window, cx: &App) -> bool {
        match self {
            ListItem::Unmeasured { focus_handle, .. } | ListItem::Measured { focus_handle, .. } => {
                focus_handle
                    .as_ref()
                    .is_some_and(|handle| handle.contains_focused(window, cx))
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct ListItemSummary {
    count: usize,
    rendered_count: usize,
    unrendered_count: usize,
    unestimated_count: usize,
    height: Pixels,
    measured_height: Pixels,
    has_focus_handles: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Count(usize);

#[derive(Clone, Debug, Default)]
struct Height(Pixels);

impl ListState {
    /// Construct a new list state, for storage on a view.
    ///
    /// The overdraw parameter controls how much extra space is rendered
    /// above and below the visible area. Elements within this area will
    /// be measured even though they are not visible. This can help ensure
    /// that the list doesn't flicker or pop in when scrolling.
    pub fn new(item_count: usize, alignment: ListAlignment, overdraw: Pixels) -> Self {
        let this = Self(Rc::new(RefCell::new(StateInner {
            last_layout_bounds: None,
            last_padding: None,
            items: SumTree::default(),
            logical_scroll_top: None,
            alignment,
            overdraw,
            scroll_handler: None,
            reset: false,
            scrollbar_drag_start_height: None,
            measuring_behavior: ListMeasuringBehavior::default(),
            short_at_top: false,
        })));
        this.splice(0..0, item_count);
        this
    }

    /// Set the list to measure all items in the list in the first layout phase.
    ///
    /// This is useful for ensuring that the scrollbar size is correct instead of based on only rendered elements.
    pub fn measure_all(self) -> Self {
        self.0.borrow_mut().measuring_behavior = ListMeasuringBehavior::Measure(false);
        self
    }

    /// Backplane's, not upstream's: a bottom aligned list with fewer rows than fit starts at the top, as a plain room's posts do.
    /// It still sticks to its end, so it scrolls by itself once it is full.
    pub fn short_at_top(self) -> Self {
        self.0.borrow_mut().short_at_top = true;
        self
    }

    /// Reset this instantiation of the list state.
    ///
    /// Note that this will cause scroll events to be dropped until the next paint.
    pub fn reset(&self, element_count: usize) {
        let old_count = {
            let state = &mut *self.0.borrow_mut();
            state.reset = true;
            state.measuring_behavior.reset();
            state.logical_scroll_top = None;
            state.scrollbar_drag_start_height = None;
            state.items.summary().count
        };

        self.splice(0..old_count, element_count);
    }

    /// The number of items in this list.
    pub fn item_count(&self) -> usize {
        self.0.borrow().items.summary().count
    }

    /// Inform the list state that the items in `old_range` have been replaced
    /// by `count` new items that must be recalculated.
    pub fn splice(&self, old_range: Range<usize>, count: usize) {
        self.splice_focusable(old_range, (0..count).map(|_| None))
    }

    /// Register with the list state that the items in `old_range` have been replaced
    /// by new items. As opposed to [`Self::splice`], this method allows an iterator of optional focus handles
    /// to be supplied to properly integrate with items in the list that can be focused. If a focused item
    /// is scrolled out of view, the list will continue to render it to allow keyboard interaction.
    pub fn splice_focusable(
        &self,
        old_range: Range<usize>,
        focus_handles: impl IntoIterator<Item = Option<FocusHandle>>,
    ) {
        let state = &mut *self.0.borrow_mut();

        let handles: Vec<Option<FocusHandle>> = focus_handles.into_iter().collect();
        let old_len = old_range.end.saturating_sub(old_range.start);
        let mut old_items = state.items.cursor::<Count>(());
        let mut new_items = old_items.slice(&Count(old_range.start), Bias::Right);
        let mut prior_heights = Vec::new();
        if old_len == handles.len() && old_len > 0 {
            prior_heights.reserve(old_len);
            let mut peek = old_items.clone();
            for _ in 0..old_len {
                prior_heights.push(peek.item().map_or(px(0.), ListItem::height_or_estimate));
                peek.next();
            }
        }
        old_items.seek_forward(&Count(old_range.end), Bias::Right);

        let spliced_count = handles.len();
        new_items.extend(
            handles.into_iter().enumerate().map(|(i, focus_handle)| {
                let estimated_height = prior_heights.get(i).copied().unwrap_or(px(0.));
                ListItem::Unmeasured { focus_handle, estimated_height }
            }),
            (),
        );
        new_items.append(old_items.suffix(), ());
        drop(old_items);
        state.items = new_items;

        if let Some(ListOffset {
            item_ix,
            offset_in_item,
        }) = state.logical_scroll_top.as_mut()
        {
            if old_range.contains(item_ix) {
                *item_ix = old_range.start;
                *offset_in_item = px(0.);
            } else if old_range.end <= *item_ix {
                *item_ix = *item_ix - (old_range.end - old_range.start) + spliced_count;
            }
        }
    }

    /// Set a handler that will be called when the list is scrolled.
    pub fn set_scroll_handler(
        &self,
        handler: impl FnMut(&ListScrollEvent, &mut Window, &mut App) + 'static,
    ) {
        self.0.borrow_mut().scroll_handler = Some(Box::new(handler))
    }

    /// Get the current scroll offset, in terms of the list's items.
    pub fn logical_scroll_top(&self) -> ListOffset {
        self.0.borrow().logical_scroll_top()
    }

    /// Scroll the list by the given offset
    pub fn scroll_by(&self, distance: Pixels) {
        if distance == px(0.) {
            return;
        }

        let state = &mut *self.0.borrow_mut();
        let start_pixel_offset = if state.alignment == ListAlignment::Bottom && state.logical_scroll_top.is_none() {
            let padding = state.last_padding.unwrap_or_default();
            let viewport_h = state.last_layout_bounds.map_or(px(0.), |b| b.size.height);
            (state.estimated_total_height() + padding.top + padding.bottom - viewport_h).max(px(0.))
        } else {
            state.scroll_top(&state.logical_scroll_top())
        };
        let y = (start_pixel_offset + distance).max(px(0.));
        let top = if state.logical_scroll_top.is_some() {
            state.relative_position(state.logical_scroll_top(), distance, y)
        } else {
            state.position_at(y)
        };
        state.logical_scroll_top = Some(top);
    }

    /// Scroll the list to the given offset
    pub fn scroll_to(&self, mut scroll_top: ListOffset) {
        let state = &mut *self.0.borrow_mut();
        let item_count = state.items.summary().count;
        if scroll_top.item_ix >= item_count {
            scroll_top.item_ix = item_count;
            scroll_top.offset_in_item = px(0.);
        }

        state.logical_scroll_top = Some(scroll_top);
    }

    /// Scroll the list to the given item, such that the item is fully visible.
    pub fn scroll_to_reveal_item(&self, ix: usize) {
        let state = &mut *self.0.borrow_mut();

        let mut scroll_top = state.logical_scroll_top();
        let height = state
            .last_layout_bounds
            .map_or(px(0.), |bounds| bounds.size.height);
        let padding = state.last_padding.unwrap_or_default();

        if ix <= scroll_top.item_ix {
            scroll_top.item_ix = ix;
            scroll_top.offset_in_item = px(0.);
        } else {
            let mut cursor = state.items.cursor::<ListItemSummary>(());
            cursor.seek(&Count(ix + 1), Bias::Right);
            let avg = state.estimated_row_height();
            let bottom = cursor.start().estimated_height(avg) + padding.top;
            let goal_top = px(0.).max(bottom - height + padding.bottom);

            cursor.seek(&EstimatedY(goal_top, avg), Bias::Left);
            let start_ix = cursor.start().count;
            let start_item_top = cursor.start().estimated_height(avg);

            if start_ix >= scroll_top.item_ix {
                scroll_top.item_ix = start_ix;
                scroll_top.offset_in_item = goal_top - start_item_top;
            }
        }

        state.logical_scroll_top = Some(scroll_top);
    }

    /// Get the bounds for the given item in window coordinates, if it's
    /// been rendered.
    pub fn bounds_for_item(&self, ix: usize) -> Option<Bounds<Pixels>> {
        let state = &*self.0.borrow();

        let bounds = state.last_layout_bounds.unwrap_or_default();
        let scroll_top = state.logical_scroll_top();
        if ix < scroll_top.item_ix {
            return None;
        }

        let mut cursor = state.items.cursor::<Dimensions<Count, Height>>(());
        cursor.seek(&Count(scroll_top.item_ix), Bias::Right);

        let scroll_top = cursor.start().1.0 + scroll_top.offset_in_item;

        cursor.seek_forward(&Count(ix), Bias::Right);
        if let Some(&ListItem::Measured { size, .. }) = cursor.item() {
            let &Dimensions(Count(count), Height(top), _) = cursor.start();
            if count == ix {
                let top = bounds.top() + top - scroll_top;
                return Some(Bounds::from_corners(
                    point(bounds.left(), top),
                    point(bounds.right(), top + size.height),
                ));
            }
        }
        None
    }

    /// Call this method when the user starts dragging the scrollbar.
    ///
    /// This will prevent the height reported to the scrollbar from changing during the drag
    /// as items in the overdraw get measured, and help offset scroll position changes accordingly.
    pub fn scrollbar_drag_started(&self) {
        let mut state = self.0.borrow_mut();
        state.scrollbar_drag_start_height = Some(state.estimated_total_height());
    }

    /// Called when the user stops dragging the scrollbar.
    ///
    /// See `scrollbar_drag_started`.
    pub fn scrollbar_drag_ended(&self) {
        self.0.borrow_mut().scrollbar_drag_start_height.take();
    }

    /// Set the offset from the scrollbar
    pub fn set_offset_from_scrollbar(&self, point: Point<Pixels>) {
        self.0.borrow_mut().set_offset_from_scrollbar(point);
    }

    /// Returns the maximum scroll offset according to measured items plus proportional estimates
    /// for unmeasured items so the scrollbar thumb does not thrash as older pages load.
    pub fn max_offset_for_scrollbar(&self) -> Size<Pixels> {
        let state = self.0.borrow();
        let bounds = state.last_layout_bounds.unwrap_or_default();

        let height = state
            .scrollbar_drag_start_height
            .unwrap_or_else(|| state.estimated_total_height());

        Size::new(Pixels::ZERO, Pixels::ZERO.max(height + state.last_padding.unwrap_or_default().top + state.last_padding.unwrap_or_default().bottom - bounds.size.height))
    }

    /// Returns the current scroll offset adjusted for the scrollbar
    pub fn scroll_px_offset_for_scrollbar(&self) -> Point<Pixels> {
        let state = &self.0.borrow();
        let logical_scroll_top = state.logical_scroll_top();

        let mut cursor = state.items.cursor::<ListItemSummary>(());
        let summary: ListItemSummary =
            cursor.summary(&Count(logical_scroll_top.item_ix), Bias::Right);
        let avg = state.estimated_row_height();
        let content_height = state.estimated_total_height();
        let viewport = state.last_layout_bounds.unwrap_or_default().size.height;
        let padding = state.last_padding.unwrap_or_default();
        let live = (content_height + padding.top + padding.bottom - viewport).max(px(0.));
        let frozen = (state.scrollbar_drag_start_height.unwrap_or(content_height) + padding.top + padding.bottom - viewport).max(px(0.));
        let offset = summary.height + avg * (summary.unestimated_count as f32) + logical_scroll_top.offset_in_item;
        let offset = project_scroll(offset, live, frozen);

        Point::new(px(0.), -offset)
    }

    /// Return the bounds of the viewport in pixels.
    pub fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.borrow().last_layout_bounds.unwrap_or_default()
    }
}

fn project_scroll(value: Pixels, from: Pixels, to: Pixels) -> Pixels {
    if from <= px(0.) || value <= px(0.) { return px(0.) }
    if value >= from { return to }
    to * (value / from)
}

#[test]
fn dragging_through_new_measurements_preserves_both_ends() {
    for h in [340., 9500., 1_000_000.] {
        for fraction in [0., 0.25, 0.5, 1.] {
            assert_eq!(project_scroll(px(2000. * fraction), px(2000.), px(h)), px(h * fraction));
        }
    }
}

impl StateInner {
    fn estimated_row_height(&self) -> Pixels {
        let s = self.items.summary();
        if s.rendered_count > 0 {
            (s.measured_height / s.rendered_count as f32).clamp(px(36.), px(240.))
        } else {
            px(84.)
        }
    }

    fn estimated_total_height(&self) -> Pixels {
        let s = self.items.summary();
        s.height + self.estimated_row_height() * (s.unestimated_count as f32)
    }

    fn visible_range(&self, height: Pixels, scroll_top: &ListOffset) -> Range<usize> {
        let mut cursor = self.items.cursor::<ListItemSummary>(());
        cursor.seek(&Count(scroll_top.item_ix), Bias::Right);
        let avg = self.estimated_row_height();
        let start_y = cursor.start().estimated_height(avg) + scroll_top.offset_in_item;
        cursor.seek_forward(&EstimatedY(start_y + height, avg), Bias::Left);
        scroll_top.item_ix..cursor.start().count + 1
    }

    fn scroll(
        &mut self,
        scroll_top: &ListOffset,
        height: Pixels,
        delta: Point<Pixels>,
        current_view: EntityId,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Drop scroll events after a reset, since we can't calculate
        // the new logical scroll top without the item heights
        if self.reset {
            return;
        }

        let padding = self.last_padding.unwrap_or_default();
        let scroll_max =
            (self.estimated_total_height() + padding.top + padding.bottom - height).max(px(0.));
        // Use the live logical_scroll_top if a splice happened since paint, preventing stale-offset jumps.
        let count = self.items.summary().count;
        let effective_top = self.logical_scroll_top.map(|mut o| {
            if o.item_ix > count {
                o.item_ix = count;
                o.offset_in_item = px(0.);
            }
            o
        }).unwrap_or(*scroll_top);
        let new_scroll_top = (self.scroll_top(&effective_top) - delta.y)
            .max(px(0.))
            .min(scroll_max);

        // Only re-pin to bottom when scrolling downward (delta.y <= 0) into the bottom edge.
        if self.alignment == ListAlignment::Bottom && delta.y <= px(0.) && new_scroll_top == scroll_max && scroll_max > px(0.) {
            self.logical_scroll_top = None;
        } else {
            self.logical_scroll_top = Some(self.relative_position(effective_top, -delta.y, new_scroll_top));
        }

        if self.scroll_handler.is_some() {
            let visible_range = self.visible_range(height, scroll_top);
            self.scroll_handler.as_mut().unwrap()(
                &ListScrollEvent {
                    visible_range,
                    count: self.items.summary().count,
                    is_scrolled: self.logical_scroll_top.is_some(),
                },
                window,
                cx,
            );
        }

        cx.notify(current_view);
    }

    fn logical_scroll_top(&self) -> ListOffset {
        self.logical_scroll_top
            .unwrap_or_else(|| match self.alignment {
                ListAlignment::Top => ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                },
                ListAlignment::Bottom => ListOffset {
                    item_ix: self.items.summary().count,
                    offset_in_item: px(0.),
                },
            })
    }

    fn scroll_top(&self, logical_scroll_top: &ListOffset) -> Pixels {
        let (start, ..) = self.items.find::<ListItemSummary, _>(
            (),
            &Count(logical_scroll_top.item_ix),
            Bias::Right,
        );
        start.estimated_height(self.estimated_row_height()) + logical_scroll_top.offset_in_item
    }

    // An estimate is safe for thumb seeks and page jumps. For a gesture
    // crossing an unknown height, keep the old row as the pixel anchor
    // until layout can consume the delta using actual heights.
    fn relative_position(&self, anchor: ListOffset, delta: Pixels, y: Pixels) -> ListOffset {
        let target = self.position_at(y);
        let viewport = self.last_layout_bounds.map_or(px(0.), |b| b.size.height);
        if delta.abs() > viewport || anchor.item_ix == self.items.summary().count {
            return target;
        }
        let prefix = |ix| self.items.find::<ListItemSummary, _>((), &Count(ix), Bias::Right).0;
        let offset = anchor.offset_in_item + delta;
        // Leading overdraw may have measured a loading placeholder. Resolve
        // even a cached predecessor from its bottom edge, so a decoded
        // picture cannot push the old visible rows down on entry.
        if offset < px(0.) && anchor.item_ix > 0 && offset >= -viewport {
            if y == px(0.) && prefix(anchor.item_ix).unrendered_count == 0 {
                return target;
            }
            return ListOffset { item_ix: anchor.item_ix, offset_in_item: offset };
        }
        if offset >= px(0.) && (anchor.offset_in_item < px(0.) ||
            prefix(anchor.item_ix).unrendered_count != prefix(target.item_ix).unrendered_count) {
            return ListOffset { item_ix: anchor.item_ix, offset_in_item: offset };
        }
        target
    }

    fn position_at(&self, y: Pixels) -> ListOffset {
        let avg = self.estimated_row_height();
        let (start, ..) = self.items.find::<ListItemSummary, _>((), &EstimatedY(y, avg), Bias::Right);
        ListOffset {
            item_ix: start.count,
            offset_in_item: (y - start.estimated_height(avg)).max(px(0.)),
        }
    }

    fn layout_all_items(
        &mut self,
        available_width: Pixels,
        render_item: &mut RenderItemFn,
        window: &mut Window,
        cx: &mut App,
    ) {
        match &mut self.measuring_behavior {
            ListMeasuringBehavior::Visible => {
                return;
            }
            ListMeasuringBehavior::Measure(has_measured) => {
                if *has_measured {
                    return;
                }
                *has_measured = true;
            }
        }

        let mut cursor = self.items.cursor::<Count>(());
        let available_item_space = size(
            AvailableSpace::Definite(available_width),
            AvailableSpace::MinContent,
        );

        let mut measured_items = Vec::default();

        for (ix, item) in cursor.enumerate() {
            let size = item.size().unwrap_or_else(|| {
                let mut element = render_item(ix, window, cx);
                element.layout_as_root(available_item_space, window, cx)
            });

            measured_items.push(ListItem::Measured {
                size,
                focus_handle: item.focus_handle(),
            });
        }

        self.items = SumTree::from_iter(measured_items, ());
    }

    fn layout_items(
        &mut self,
        available_width: Option<Pixels>,
        available_height: Pixels,
        padding: &Edges<Pixels>,
        render_item: &mut RenderItemFn,
        window: &mut Window,
        cx: &mut App,
    ) -> LayoutItemsResponse {
        let old_items = self.items.clone();
        let mut measured_items = VecDeque::new();
        let mut changed = false;
        let mut item_layouts = VecDeque::new();
        let mut rendered_height = padding.top;
        let mut max_item_width = px(0.);
        let mut scroll_top = self.logical_scroll_top();
        let mut rendered_focused_item = false;

        let available_item_space = size(
            available_width.map_or(AvailableSpace::MinContent, |width| {
                AvailableSpace::Definite(width)
            }),
            AvailableSpace::MinContent,
        );

        let mut cursor = old_items.cursor::<Count>(());

        // Resolve a backward gesture before the forward pass. Reuse the
        // elements so even expensive markdown rows are laid out just once.
        let mut preceding = VecDeque::new();
        if scroll_top.offset_in_item < px(0.) && self.logical_scroll_top.is_some() {
            while scroll_top.offset_in_item < px(0.) && scroll_top.item_ix > 0 {
                scroll_top.item_ix -= 1;
                let mut element = render_item(scroll_top.item_ix, window, cx);
                let size = element.layout_as_root(available_item_space, window, cx);
                scroll_top.offset_in_item += size.height;
                preceding.push_front((element, size));
            }
            scroll_top.offset_in_item = scroll_top.offset_in_item.max(px(0.));
            self.logical_scroll_top = Some(scroll_top);
        }

        // Render items after the scroll top, including those in the trailing overdraw
        cursor.seek(&Count(scroll_top.item_ix), Bias::Right);
        for (ix, item) in cursor.by_ref().enumerate() {
            let visible_height = rendered_height - scroll_top.offset_in_item;
            if visible_height >= available_height + self.overdraw {
                break;
            }

            // Use the previously cached height and focus handle if available
            let mut size = item.size();

            // If we're within the visible area or the height wasn't cached, render and measure the item's element
            if visible_height < available_height || size.is_none() {
                let item_index = scroll_top.item_ix + ix;
                let (element, element_size) = preceding.pop_front().unwrap_or_else(|| {
                    let mut element = render_item(item_index, window, cx);
                    let size = element.layout_as_root(available_item_space, window, cx);
                    (element, size)
                });
                changed |= size != Some(element_size);
                size = Some(element_size);
                if visible_height < available_height {
                    item_layouts.push_back(ItemLayout {
                        index: item_index,
                        element,
                        size: element_size,
                    });
                    if item.contains_focused(window, cx) {
                        rendered_focused_item = true;
                    }
                }
            }

            let size = size.unwrap();
            rendered_height += size.height;
            max_item_width = max_item_width.max(size.width);
            measured_items.push_back(ListItem::Measured {
                size,
                focus_handle: item.focus_handle(),
            });
        }
        rendered_height += padding.bottom;

        // Prepare to start walking upward from the item at the scroll top.
        cursor.seek(&Count(scroll_top.item_ix), Bias::Right);

        // If the rendered items do not fill the visible region, then adjust
        // the scroll top upward.
        if rendered_height - scroll_top.offset_in_item < available_height {
            while rendered_height < available_height {
                cursor.prev();
                if let Some(item) = cursor.item() {
                    let item_index = cursor.start().0;
                    let mut element = render_item(item_index, window, cx);
                    let element_size = element.layout_as_root(available_item_space, window, cx);
                    changed |= item.size() != Some(element_size);
                    let focus_handle = item.focus_handle();
                    rendered_height += element_size.height;
                    measured_items.push_front(ListItem::Measured {
                        size: element_size,
                        focus_handle,
                    });
                    item_layouts.push_front(ItemLayout {
                        index: item_index,
                        element,
                        size: element_size,
                    });
                    if item.contains_focused(window, cx) {
                        rendered_focused_item = true;
                    }
                } else {
                    break;
                }
            }

            scroll_top = ListOffset {
                item_ix: cursor.start().0,
                offset_in_item: rendered_height - available_height,
            };

            match self.alignment {
                ListAlignment::Top => {
                    scroll_top.offset_in_item = scroll_top.offset_in_item.max(px(0.));
                    self.logical_scroll_top = Some(scroll_top);
                }
                ListAlignment::Bottom => {
                    scroll_top = ListOffset {
                        item_ix: cursor.start().0,
                        offset_in_item: rendered_height - available_height,
                    };
                    if self.short_at_top {
                        scroll_top.offset_in_item = scroll_top.offset_in_item.max(px(0.));
                    }
                    self.logical_scroll_top = None;
                }
            };
        }

        // Measure items in the leading overdraw
        let mut leading_overdraw = scroll_top.offset_in_item;
        while leading_overdraw < self.overdraw {
            cursor.prev();
            if let Some(item) = cursor.item() {
                let size = if let ListItem::Measured { size, .. } = item {
                    *size
                } else {
                    changed = true;
                    let mut element = render_item(cursor.start().0, window, cx);
                    element.layout_as_root(available_item_space, window, cx)
                };

                leading_overdraw += size.height;
                measured_items.push_front(ListItem::Measured {
                    size,
                    focus_handle: item.focus_handle(),
                });
            } else {
                break;
            }
        }

        // A pure scroll through measured items leaves the persistent tree
        // intact. Still render all visible rows for input and selection.
        if changed {
            let measured_range = cursor.start().0..(cursor.start().0 + measured_items.len());
            let mut cursor = old_items.cursor::<Count>(());
            let mut new_items = cursor.slice(&Count(measured_range.start), Bias::Right);
            new_items.extend(measured_items, ());
            cursor.seek(&Count(measured_range.end), Bias::Right);
            new_items.append(cursor.suffix(), ());
            self.items = new_items;
        }

        // A downward gesture can cross several previously unknown rows.
        // Normalize only after writing all their measurements to the tree.
        while item_layouts.len() > 1 && scroll_top.offset_in_item >= item_layouts[0].size.height {
            let skipped = item_layouts.pop_front().unwrap();
            scroll_top.offset_in_item -= skipped.size.height;
            scroll_top.item_ix += 1;
            if self.logical_scroll_top.is_some() {
                self.logical_scroll_top = Some(scroll_top);
            }
            if rendered_focused_item {
                let mut focus = old_items.cursor::<Count>(());
                focus.seek(&Count(skipped.index), Bias::Right);
                if focus.item().is_some_and(|item| item.contains_focused(window, cx)) {
                    rendered_focused_item = false;
                }
            }
        }

        // If none of the visible items are focused, check if an off-screen item is focused
        // and include it to be rendered after the visible items so keyboard interaction continues
        // to work for it.
        if !rendered_focused_item {
            let mut cursor = self
                .items
                .filter::<_, Count>((), |summary| summary.has_focus_handles);
            cursor.next();
            while let Some(item) = cursor.item() {
                if item.contains_focused(window, cx) {
                    let item_index = cursor.start().0;
                    let mut element = render_item(cursor.start().0, window, cx);
                    let size = element.layout_as_root(available_item_space, window, cx);
                    item_layouts.push_back(ItemLayout {
                        index: item_index,
                        element,
                        size,
                    });
                    break;
                }
                cursor.next();
            }
        }

        LayoutItemsResponse {
            max_item_width,
            scroll_top,
            item_layouts,
        }
    }

    fn prepaint_items(
        &mut self,
        bounds: Bounds<Pixels>,
        padding: Edges<Pixels>,
        autoscroll: bool,
        render_item: &mut RenderItemFn,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<LayoutItemsResponse, ListOffset> {
        window.transact(|window| {
            match self.measuring_behavior {
                ListMeasuringBehavior::Measure(has_measured) if !has_measured => {
                    self.layout_all_items(bounds.size.width, render_item, window, cx);
                }
                _ => {}
            }

            let mut layout_response = self.layout_items(
                Some(bounds.size.width),
                bounds.size.height,
                &padding,
                render_item,
                window,
                cx,
            );

            // Avoid honoring autoscroll requests from elements other than our children.
            window.take_autoscroll();

            // Only paint the visible items, if there is actually any space for them (taking padding into account)
            if bounds.size.height > padding.top + padding.bottom {
                let mut item_origin = bounds.origin + Point::new(px(0.), padding.top);
                item_origin.y -= layout_response.scroll_top.offset_in_item;
                for item in &mut layout_response.item_layouts {
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        item.element.prepaint_at(item_origin, window, cx);
                    });

                    if let Some(autoscroll_bounds) = window.take_autoscroll()
                        && autoscroll
                    {
                        if autoscroll_bounds.top() < bounds.top() {
                            return Err(ListOffset {
                                item_ix: item.index,
                                offset_in_item: autoscroll_bounds.top() - item_origin.y,
                            });
                        } else if autoscroll_bounds.bottom() > bounds.bottom() {
                            let mut cursor = self.items.cursor::<Count>(());
                            cursor.seek(&Count(item.index), Bias::Right);
                            let mut height = bounds.size.height - padding.top - padding.bottom;

                            // Account for the height of the element down until the autoscroll bottom.
                            height -= autoscroll_bounds.bottom() - item_origin.y;

                            // Keep decreasing the scroll top until we fill all the available space.
                            while height > Pixels::ZERO {
                                cursor.prev();
                                let Some(item) = cursor.item() else { break };

                                let size = item.size().unwrap_or_else(|| {
                                    let mut item = render_item(cursor.start().0, window, cx);
                                    let item_available_size =
                                        size(bounds.size.width.into(), AvailableSpace::MinContent);
                                    item.layout_as_root(item_available_size, window, cx)
                                });
                                height -= size.height;
                            }

                            return Err(ListOffset {
                                item_ix: cursor.start().0,
                                offset_in_item: if height < Pixels::ZERO {
                                    -height
                                } else {
                                    Pixels::ZERO
                                },
                            });
                        }
                    }

                    item_origin.y += item.size.height;
                }
            } else {
                layout_response.item_layouts.clear();
            }

            Ok(layout_response)
        })
    }

    // Scrollbar support

    fn set_offset_from_scrollbar(&mut self, point: Point<Pixels>) {
        let Some(bounds) = self.last_layout_bounds else {
            return;
        };
        let height = bounds.size.height;

        let padding = self.last_padding.unwrap_or_default();
        let content_height = self.estimated_total_height();
        let scroll_max = (content_height + padding.top + padding.bottom - height).max(px(0.));
        // A newly measured row can double or halve the estimated height mid-drag.
        // Map between the two ranges, keeping both ends anchored.
        let frozen = (self.scrollbar_drag_start_height.unwrap_or(content_height) + padding.top + padding.bottom - height).max(px(0.));
        let new_scroll_top = project_scroll(-point.y, frozen, scroll_max);

        if self.alignment == ListAlignment::Bottom && new_scroll_top == scroll_max && scroll_max > px(0.) {
            self.logical_scroll_top = None;
        } else {
            self.logical_scroll_top = Some(self.position_at(new_scroll_top));
        }
    }
}

impl std::fmt::Debug for ListItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unmeasured { .. } => write!(f, "Unrendered"),
            Self::Measured { size, .. } => f.debug_struct("Rendered").field("size", size).finish(),
        }
    }
}

/// An offset into the list's items, in terms of the item index and the number
/// of pixels off the top left of the item.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListOffset {
    /// The index of an item in the list
    pub item_ix: usize,
    /// The number of pixels to offset from the item index.
    pub offset_in_item: Pixels,
}

impl Element for List {
    type RequestLayoutState = ();
    type PrepaintState = ListPrepaintState;

    fn id(&self) -> Option<crate::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (crate::LayoutId, Self::RequestLayoutState) {
        let layout_id = match self.sizing_behavior {
            ListSizingBehavior::Infer => {
                let mut style = Style::default();
                style.overflow.y = Overflow::Scroll;
                style.refine(&self.style);
                window.with_text_style(style.text_style().cloned(), |window| {
                    let state = &mut *self.state.0.borrow_mut();

                    let available_height = if let Some(last_bounds) = state.last_layout_bounds {
                        last_bounds.size.height
                    } else {
                        // If we don't have the last layout bounds (first render),
                        // we might just use the overdraw value as the available height to layout enough items.
                        state.overdraw
                    };
                    let padding = style.padding.to_pixels(
                        state.last_layout_bounds.unwrap_or_default().size.into(),
                        window.rem_size(),
                    );

                    let layout_response = state.layout_items(
                        None,
                        available_height,
                        &padding,
                        &mut self.render_item,
                        window,
                        cx,
                    );
                    let max_element_width = layout_response.max_item_width;

                    let summary = state.items.summary();
                    let total_height = summary.height;

                    window.request_measured_layout(
                        style,
                        move |known_dimensions, available_space, _window, _cx| {
                            let width =
                                known_dimensions
                                    .width
                                    .unwrap_or(match available_space.width {
                                        AvailableSpace::Definite(x) => x,
                                        AvailableSpace::MinContent | AvailableSpace::MaxContent => {
                                            max_element_width
                                        }
                                    });
                            let height = match available_space.height {
                                AvailableSpace::Definite(height) => total_height.min(height),
                                AvailableSpace::MinContent | AvailableSpace::MaxContent => {
                                    total_height
                                }
                            };
                            size(width, height)
                        },
                    )
                })
            }
            ListSizingBehavior::Auto => {
                let mut style = Style::default();
                style.refine(&self.style);
                window.with_text_style(style.text_style().cloned(), |window| {
                    window.request_layout(style, None, cx)
                })
            }
        };
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> ListPrepaintState {
        let state = &mut *self.state.0.borrow_mut();
        state.reset = false;

        let mut style = Style::default();
        style.refine(&self.style);

        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);

        // If the width of the list has changed, invalidate all cached item heights
        if state
            .last_layout_bounds
            .is_none_or(|last_bounds| last_bounds.size.width != bounds.size.width)
        {
            let new_items = SumTree::from_iter(
                state.items.iter().map(|item| ListItem::Unmeasured {
                    focus_handle: item.focus_handle(),
                    estimated_height: item.height_or_estimate(),
                }),
                (),
            );

            state.items = new_items;
        }

        let padding = style
            .padding
            .to_pixels(bounds.size.into(), window.rem_size());
        let layout =
            match state.prepaint_items(bounds, padding, true, &mut self.render_item, window, cx) {
                Ok(layout) => layout,
                Err(autoscroll_request) => {
                    state.logical_scroll_top = Some(autoscroll_request);
                    state
                        .prepaint_items(bounds, padding, false, &mut self.render_item, window, cx)
                        .unwrap()
                }
            };

        state.last_layout_bounds = Some(bounds);
        state.last_padding = Some(padding);
        ListPrepaintState { hitbox, layout }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<crate::Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let current_view = window.current_view();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for item in &mut prepaint.layout.item_layouts {
                item.element.paint(window, cx);
            }
        });

        let list_state = self.state.clone();
        let height = bounds.size.height;
        let scroll_top = prepaint.layout.scroll_top;
        let hitbox_id = prepaint.hitbox.id;
        window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox_id.should_handle_scroll(window) {
                // Backplane: this event's own movement. `scroll` starts from the live place, which already has the frame's earlier events in it.
                let pixel_delta = event.delta.pixel_delta(px(20.));
                list_state.0.borrow_mut().scroll(
                    &scroll_top,
                    height,
                    pixel_delta,
                    current_view,
                    window,
                    cx,
                )
            }
        });
    }
}

impl IntoElement for List {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Styled for List {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl sum_tree::Item for ListItem {
    type Summary = ListItemSummary;

    fn summary(&self, _: ()) -> Self::Summary {
        match self {
            ListItem::Unmeasured { focus_handle, estimated_height } => ListItemSummary {
                count: 1,
                rendered_count: 0,
                unrendered_count: 1,
                unestimated_count: usize::from(*estimated_height == px(0.)),
                height: *estimated_height,
                measured_height: px(0.),
                has_focus_handles: focus_handle.is_some(),
            },
            ListItem::Measured {
                size, focus_handle, ..
            } => ListItemSummary {
                count: 1,
                rendered_count: 1,
                unrendered_count: 0,
                unestimated_count: 0,
                height: size.height,
                measured_height: size.height,
                has_focus_handles: focus_handle.is_some(),
            },
        }
    }
}

impl sum_tree::ContextLessSummary for ListItemSummary {
    fn zero() -> Self {
        Default::default()
    }

    fn add_summary(&mut self, summary: &Self) {
        self.count += summary.count;
        self.rendered_count += summary.rendered_count;
        self.unrendered_count += summary.unrendered_count;
        self.unestimated_count += summary.unestimated_count;
        self.height += summary.height;
        self.measured_height += summary.measured_height;
        self.has_focus_handles |= summary.has_focus_handles;
    }
}

impl<'a> sum_tree::Dimension<'a, ListItemSummary> for Count {
    fn zero(_cx: ()) -> Self {
        Default::default()
    }

    fn add_summary(&mut self, summary: &'a ListItemSummary, _: ()) {
        self.0 += summary.count;
    }
}

impl<'a> sum_tree::Dimension<'a, ListItemSummary> for Height {
    fn zero(_cx: ()) -> Self {
        Default::default()
    }

    fn add_summary(&mut self, summary: &'a ListItemSummary, _: ()) {
        self.0 += summary.height;
    }
}

impl sum_tree::SeekTarget<'_, ListItemSummary, ListItemSummary> for Count {
    fn cmp(&self, other: &ListItemSummary, _: ()) -> std::cmp::Ordering {
        self.0.partial_cmp(&other.count).unwrap()
    }
}

// A sum tree prefix carries both measured pixels and the number of rows
// with no measurement yet. Use the same estimate for both directions of
// the mapping, including drag seeks, without walking from the first row.
struct EstimatedY(Pixels, Pixels);

impl ListItemSummary {
    fn estimated_height(&self, avg: Pixels) -> Pixels {
        self.height + avg * self.unestimated_count as f32
    }
}

impl sum_tree::SeekTarget<'_, ListItemSummary, ListItemSummary> for EstimatedY {
    fn cmp(&self, other: &ListItemSummary, _: ()) -> std::cmp::Ordering {
        self.0.partial_cmp(&other.estimated_height(self.1)).unwrap()
    }
}

impl sum_tree::SeekTarget<'_, ListItemSummary, ListItemSummary> for Height {
    fn cmp(&self, other: &ListItemSummary, _: ()) -> std::cmp::Ordering {
        self.0.partial_cmp(&other.height).unwrap()
    }
}

#[cfg(test)]
mod test {

    use gpui::{ScrollDelta, ScrollWheelEvent};

    use crate::{self as gpui, TestAppContext};

    #[gpui::test]
    fn test_reset_after_paint_before_scroll(cx: &mut TestAppContext) {
        use crate::{
            AppContext, Context, Element, IntoElement, ListState, Render, Styled, Window, div,
            list, point, px, size,
        };

        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.));

        // Ensure that the list is scrolled to the top
        state.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.0),
        });

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(10.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        // Paint
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(20.)), |_, cx| {
            cx.new(|_| TestView(state.clone()))
        });

        // Reset
        state.reset(5);

        // And then receive a scroll event _before_ the next paint
        cx.simulate_event(ScrollWheelEvent {
            position: point(px(1.), px(1.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-500.))),
            ..Default::default()
        });

        // Scroll position should stay at the top of the list
        assert_eq!(state.logical_scroll_top().item_ix, 0);
        assert_eq!(state.logical_scroll_top().offset_in_item, px(0.));
    }

    #[gpui::test]
    fn test_scroll_by_positive_and_negative_distance(cx: &mut TestAppContext) {
        use crate::{
            AppContext, Context, Element, IntoElement, ListState, Render, Styled, Window, div,
            list, point, px, size,
        };

        let cx = cx.add_empty_window();

        let state = ListState::new(5, crate::ListAlignment::Top, px(10.));

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| {
                    div().h(px(20.)).w_full().into_any()
                })
                .w_full()
                .h_full()
            }
        }

        // Paint
        cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), |_, cx| {
            cx.new(|_| TestView(state.clone()))
        });

        // Test positive distance: start at item 1, move down 30px
        state.scroll_by(px(30.));

        // Should move to item 2
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 1);
        assert_eq!(offset.offset_in_item, px(10.));

        // Test negative distance: start at item 2, move up 30px
        state.scroll_by(px(-30.));

        // Should move back to item 1
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 0);
        assert_eq!(offset.offset_in_item, px(0.));

        // Test zero distance
        state.scroll_by(px(0.));
        let offset = state.logical_scroll_top();
        assert_eq!(offset.item_ix, 0);
        assert_eq!(offset.offset_in_item, px(0.));
    }

    #[gpui::test]
    fn test_bottom_aligned_scroll_by_up_breaks_follow_and_inplace_splice_preserves_height(cx: &mut TestAppContext) {
        use crate::{
            AppContext, Context, Element, IntoElement, ListState, Render, Styled, Window, div,
            list, point, px, size,
        };

        let cx = cx.add_empty_window();
        let state = ListState::new(30, crate::ListAlignment::Bottom, px(100.));

        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| div().h(px(40.)).w_full().into_any())
                    .w_full()
                    .h_full()
            }
        }

        cx.draw(point(px(0.), px(0.)), size(px(200.), px(200.)), |_, cx| {
            cx.new(|_| TestView(state.clone()))
        });

        // Initially following the bottom: item_ix == 30
        assert_eq!(state.logical_scroll_top().item_ix, 30);
        let max_before = state.max_offset_for_scrollbar().height;
        assert!(max_before > px(0.));

        // In-place splice on the last item (streaming update) must NOT collapse measured height or double-count
        let height_before = state.0.borrow().items.summary().height;
        let est_before = state.0.borrow().estimated_total_height();
        state.splice(29..30, 1);
        assert_eq!(state.0.borrow().items.summary().height, height_before);
        assert_eq!(state.0.borrow().estimated_total_height(), est_before);

        // Scrollbar thumb drag on a partially measured list maps smoothly across unmeasured items
        state.scrollbar_drag_started();
        let drag_max = state.max_offset_for_scrollbar().height;
        state.set_offset_from_scrollbar(point(px(0.), -(drag_max * 0.25)));
        let dragged = state.logical_scroll_top();
        assert!(dragged.item_ix > 0 && dragged.item_ix < 20, "expected proportional mid-top drag, got {dragged:?}");
        state.scrollbar_drag_ended();

        // Reset back to bottom-follow, then verify scrolling UP by 120px breaks follow immediately
        state.scroll_to(gpui::ListOffset { item_ix: 30, offset_in_item: px(0.) });
        state.0.borrow_mut().logical_scroll_top = None;
        state.scroll_by(px(-120.));
        let top = state.logical_scroll_top();
        assert!(top.item_ix < 30, "expected PageUp/scroll_by(-120) to break bottom-follow, got {top:?}");
    }

    #[gpui::test]
    fn test_short_at_top_starts_at_the_top_and_still_sticks_to_the_end(cx: &mut TestAppContext) {
        use crate::{
            AppContext, Bounds, Context, IntoElement, ListState, Pixels, Render, Styled, Window,
            canvas, list, point, px, size,
        };
        use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

        type Seen = Rc<RefCell<BTreeMap<usize, Bounds<Pixels>>>>;
        struct TestView(ListState, Rc<RefCell<Vec<f32>>>, Seen);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let (heights, seen) = (self.1.clone(), self.2.clone());
                list(self.0.clone(), move |ix, _, _| {
                    let seen = seen.clone();
                    canvas(
                        move |bounds, _, _| {
                            seen.borrow_mut().insert(ix, bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .w_full()
                    .h(px(heights.borrow()[ix]))
                    .into_any_element()
                })
                .w_full()
                .h_full()
                .py(px(4.))
            }
        }

        let cx = cx.add_empty_window();
        for flag in [true, false] {
            let state = ListState::new(3, crate::ListAlignment::Bottom, px(100.));
            let state = if flag { state.short_at_top() } else { state };
            let heights = Rc::new(RefCell::new(vec![20.; 3]));
            let seen = Seen::default();
            let view = cx.new(|_| TestView(state.clone(), heights.clone(), seen.clone()));
            let id = view.entity_id();
            macro_rules! draw {
                () => {{
                    seen.borrow_mut().clear();
                    let view = view.clone();
                    cx.draw(point(px(0.), px(0.)), size(px(100.), px(100.)), move |_, _| view);
                    let seen = seen.borrow();
                    (seen[seen.keys().next().unwrap()].top(), seen[seen.keys().last().unwrap()].bottom())
                }};
            }

            // Three rows of 20 in a view of 100 with 4 above and below
            let short = if flag { (px(4.), px(64.)) } else { (px(36.), px(96.)) };
            assert_eq!(draw!(), short, "flag {flag}");

            // The wheel does not move them, up or down, and the end is still followed
            for dy in [30., -30.] {
                let top = state.logical_scroll_top();
                cx.update(|window, cx| {
                    state.0.borrow_mut().scroll(&top, px(100.), point(px(0.), px(dy)), id, window, cx)
                });
                assert_eq!(draw!(), short, "flag {flag}, wheel {dy}");
                assert_eq!(state.logical_scroll_top().item_ix, 3);
            }

            // One more row than before, then more than fit: the last one stands at the bottom edge
            heights.borrow_mut().push(20.);
            state.splice(3..3, 1);
            assert_eq!(draw!(), if flag { (px(4.), px(84.)) } else { (px(16.), px(96.)) }, "flag {flag}");
            heights.borrow_mut().extend([20., 20.]);
            state.splice(4..4, 2);
            assert_eq!(draw!().1, px(96.), "flag {flag}, full");

            // The last row grows: its end stays at the edge
            heights.borrow_mut()[5] = 35.;
            state.splice(5..6, 1);
            assert_eq!(draw!().1, px(96.), "flag {flag}, grown");
        }
    }

    #[gpui::test]
    fn test_the_wheel_moves_the_list_as_far_as_it_is_turned_however_many_events_a_frame_has(cx: &mut TestAppContext) {
        use crate::{Context, IntoElement, ListState, PlatformInput, Render, Styled, VisualTestContext, Window, div, list, point, px};

        // 30 rows of 40 px in a pane of 200 px: its end is at 1000
        let state = ListState::new(30, crate::ListAlignment::Bottom, px(2000.));
        struct TestView(ListState);
        impl Render for TestView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                list(self.0.clone(), |_, _, _| div().h(px(40.)).w_full().into_any()).w(px(200.)).h(px(200.))
            }
        }
        let (_, cx) = cx.add_window_view(|_, _| TestView(state.clone()));
        let from = |cx: &mut VisualTestContext, y: f32| {
            state.scroll_to(gpui::ListOffset { item_ix: (y / 40.) as usize, offset_in_item: px(y % 40.) });
            cx.update(|window, _| window.refresh());
        };
        // the window draws once `update` is over: these events are one frame's
        let turn = |cx: &mut VisualTestContext, events: &[ScrollDelta]| cx.update(|window, cx| for delta in events {
            window.dispatch_event(PlatformInput::ScrollWheel(ScrollWheelEvent { position: point(px(50.), px(50.)), delta: *delta, ..Default::default() }), cx);
        });
        let at = || { let top = state.logical_scroll_top(); top.item_ix as f32 * 40. + f32::from(top.offset_in_item) };
        let pixels = |y: f32| ScrollDelta::Pixels(point(px(0.), px(y)));
        let lines = |y: f32| ScrollDelta::Lines(point(0., y));

        // a touchpad's pixels and a wheel's lines (20 px each), up and down: three events in one frame, and one in each of three
        for (event, moves) in [(pixels(-7.5), 7.5), (pixels(7.5), -7.5), (lines(-1.), 20.), (lines(3.), -60.)] {
            from(cx, 500.); turn(cx, &[event]); assert_eq!(at(), 500. + moves, "one event of {event:?}");
            from(cx, 500.); turn(cx, &[event; 3]); assert_eq!(at(), 500. + 3. * moves, "three of {event:?} in one frame");
            from(cx, 500.); for _ in 0..3 { turn(cx, &[event]); } assert_eq!(at(), 500. + 3. * moves, "three of {event:?} in three frames");
        }
        // there and back within a frame
        from(cx, 500.); turn(cx, &[pixels(-30.), pixels(-30.), pixels(60.)]); assert_eq!(at(), 500.);

        // the end is followed again when the last event reaches it, and not before
        from(cx, 960.); turn(cx, &[pixels(-15.); 2]); assert_eq!(at(), 990.);
        from(cx, 960.); turn(cx, &[pixels(-15.); 3]); assert_eq!(state.logical_scroll_top().item_ix, 30);

        // three rows come above the reader between two events of a frame: they stay on their row, moved by both
        from(cx, 500.);
        cx.update(|window, cx| {
            let event = || PlatformInput::ScrollWheel(ScrollWheelEvent { position: point(px(50.), px(50.)), delta: pixels(-10.), ..Default::default() });
            window.dispatch_event(event(), cx);
            state.splice(0..0, 3);
            window.dispatch_event(event(), cx);
        });
        assert_eq!(at(), 500. + 3. * 40. + 20.);
    }
}
