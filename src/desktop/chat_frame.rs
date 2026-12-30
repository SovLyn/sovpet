// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! The input surface itself: no surrounding panel or animated chrome.

use gpui::{
    Bounds, ContentMask, IntoElement, PathBuilder, Pixels, Window, canvas, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, rgb, rgba,
};

use crate::platform::chat::COMPOSER_RADIUS;

pub(super) fn background(over_limit: bool) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(px(COMPOSER_RADIUS as f32))
        .bg(rgba(0x23262bcc))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    paint_border(bounds, over_limit, window);
                },
            )
            .size_full(),
        )
}

fn paint_border(bounds: Bounds<Pixels>, over_limit: bool, window: &mut Window) {
    let stroke = px(1.5);
    let inset = stroke / 2.;
    let (left, right) = (bounds.left() + inset, bounds.right() - inset);
    let (top, bottom) = (bounds.top() + inset, bounds.bottom() - inset);
    if right <= left || bottom <= top {
        return;
    }
    let r = (px(COMPOSER_RADIUS as f32) - inset)
        .min((right - left) / 2.)
        .min((bottom - top) / 2.);
    let mut outline = PathBuilder::stroke(stroke);
    outline.move_to(point(left + r, top));
    outline.line_to(point(right - r, top));
    outline.arc_to(point(r, r), px(0.), false, true, point(right, top + r));
    outline.line_to(point(right, bottom - r));
    outline.arc_to(point(r, r), px(0.), false, true, point(right - r, bottom));
    outline.line_to(point(left + r, bottom));
    outline.arc_to(point(r, r), px(0.), false, true, point(left, bottom - r));
    outline.line_to(point(left, top + r));
    outline.arc_to(point(r, r), px(0.), false, true, point(left + r, top));
    outline.close();
    let Ok(outline) = outline.build() else { return };
    if over_limit {
        window.paint_path(outline, rgb(0xe9b68a));
        return;
    }
    // GPUI accepts two stops per gradient. Paint neighboring sections of the
    // same outline with matching colors at the joins, leaving the fill separate.
    let stops = [
        (0., 0x96e761),
        (0.34, 0x2cdbb7),
        (0.65, 0x617cfb),
        (1., 0xcd69ec),
    ];
    let x = |at| bounds.left() + bounds.size.width * at;
    for stops in stops.windows(2) {
        let [(start, from), (end, to)] = [stops[0], stops[1]];
        let clip = Bounds::from_corners(
            point(x(start), bounds.top()),
            point(x(end), bounds.bottom()),
        );
        let gradient = linear_gradient(
            90.,
            linear_color_stop(rgb(from), 0.),
            linear_color_stop(rgb(to), 1.),
        );
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            window.paint_path(outline.clone(), gradient);
        });
    }
}
