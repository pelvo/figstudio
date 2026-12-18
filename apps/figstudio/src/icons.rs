//! Line icons painted with egui shapes on a 16-unit grid (crisp at any scale, no icon font),
//! and the icon button the chrome uses.

use egui::epaint::CubicBezierShape;
use egui::{
    Color32, CornerRadius, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui,
    WidgetInfo, WidgetType, vec2,
};

use crate::anim::{self, Spring};
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Sidebar,
    Inspector,
    More,
    Search,
    Plus,
    Minus,
    Close,
    Select,
    Hand,
    Zoom,
    Fit,
    Page,
    Frame,
    Text,
    Component,
    Instance,
    Group,
    Rect,
    Ellipse,
    Vector,
    Pencil,
    Line,
    Section,
    Slice,
    Image,
    Dot,
    Warning,
    Gear,
    Keyboard,
    Sparkle,
    Info,
    Grid,
    List,
    Play,
    Pause,
    /// A small downward chevron, for a button's menu.
    Chevron,
    /// Start again (a circular arrow).
    Restart,
    /// Visible (an eye) and hidden (the eye struck through), for layer rows.
    Eye,
    EyeOff,
    /// Locked and unlocked padlocks, for layer rows.
    Lock,
    Unlock,
    /// Align the selection to its left, centre or right edge, or its top, middle or bottom.
    AlignLeft,
    AlignHCenter,
    AlignRight,
    AlignTop,
    AlignVCenter,
    AlignBottom,
    /// A stack of layers (arrange), two overlapping shapes (boolean operations).
    Layers,
    Boolean,
    /// Duplicate, copy to the clipboard, delete, mirror, and a link.
    Duplicate,
    Copy,
    Trash,
    FlipH,
    FlipV,
    Link,
    Check,
    Move,
    Resize,
    Drop,
    Fill,
    StrokeBox,
    Variable,
    AutoLayout,
    Constraints,
    Export,
    Opacity,
    Corner,
    Blur,
    ArrowDown,
    ArrowRight,
    Wrap,
    TextLeft,
    TextCenter,
    TextRight,
    TextJustify,
    Star,
    Polygon,
    Undo,
    Redo,
    Clock,
}

/// The icon for a node type in the layer tree.
pub fn for_kind(kind: &str) -> Icon {
    match kind {
        "FRAME" => Icon::Frame,
        "SECTION" => Icon::Section,
        "GROUP" => Icon::Group,
        "SYMBOL" => Icon::Component,
        "INSTANCE" => Icon::Instance,
        "TEXT" => Icon::Text,
        "VECTOR" | "BOOLEAN_OPERATION" | "STAR" | "REGULAR_POLYGON" => Icon::Vector,
        "LINE" => Icon::Line,
        "ELLIPSE" => Icon::Ellipse,
        "RECTANGLE" | "ROUNDED_RECTANGLE" => Icon::Rect,
        "SLICE" => Icon::Slice,
        _ => Icon::Dot,
    }
}

/// Maps the 16-unit design grid onto `rect` (centred, square).
#[derive(Clone, Copy)]
struct Grid {
    origin: Pos2,
    scale: f32,
}

impl Grid {
    fn new(rect: Rect) -> Self {
        let scale = rect.width().min(rect.height()) / 16.0;
        Self {
            origin: rect.center() - vec2(8.0, 8.0) * scale,
            scale,
        }
    }
    fn p(self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.scale
    }
    fn ps(self, points: &[(f32, f32)]) -> Vec<Pos2> {
        points.iter().map(|&(x, y)| self.p(x, y)).collect()
    }
    fn rect(self, x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(self.p(x0, y0), self.p(x1, y1))
    }
}

/// Paints `icon` into `rect` in `color`.
pub fn paint(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    let g = Grid::new(rect);
    let w = (1.3 * g.scale).max(1.0);
    let stroke = Stroke::new(w, color);
    let line = |a: (f32, f32), b: (f32, f32)| {
        painter.line_segment([g.p(a.0, a.1), g.p(b.0, b.1)], stroke);
    };
    // A line with round ends (egui strokes have butt caps).
    let capsule = |a: (f32, f32), b: (f32, f32)| {
        line(a, b);
        painter.circle_filled(g.p(a.0, a.1), w / 2.0, color);
        painter.circle_filled(g.p(b.0, b.1), w / 2.0, color);
    };
    let path = |points: &[(f32, f32)], closed: bool| {
        let points = g.ps(points);
        painter.add(if closed {
            Shape::closed_line(points, stroke)
        } else {
            Shape::line(points, stroke)
        });
    };
    let round_rect = |r: Rect, radius: f32| {
        let radius = CornerRadius::from(radius * g.scale);
        painter.rect_stroke(r, radius, stroke, StrokeKind::Middle);
    };
    match icon {
        Icon::Sidebar | Icon::Inspector => {
            round_rect(g.rect(1.5, 2.5, 14.5, 13.5), 2.5);
            let x = if icon == Icon::Sidebar { 6.0 } else { 10.0 };
            line((x, 2.5), (x, 13.5));
        }
        Icon::More => {
            for x in [3.5, 8.0, 12.5] {
                painter.circle_filled(g.p(x, 8.0), 1.3 * g.scale, color);
            }
        }
        Icon::Search | Icon::Zoom => {
            painter.circle_stroke(g.p(7.0, 7.0), 4.6 * g.scale, stroke);
            capsule((10.6, 10.6), (13.8, 13.8));
            if icon == Icon::Zoom {
                line((5.0, 7.0), (9.0, 7.0));
                line((7.0, 5.0), (7.0, 9.0));
            }
        }
        Icon::Eye | Icon::EyeOff => {
            // An almond: two arcs between the corners of the eye.
            let arc = |sign: f32| -> Vec<(f32, f32)> {
                (0..=12)
                    .map(|i| {
                        let t = i as f32 / 12.0;
                        (
                            1.5 + 13.0 * t,
                            8.0 + sign * 4.6 * (std::f32::consts::PI * t).sin(),
                        )
                    })
                    .collect()
            };
            let mut outline = arc(-1.0);
            outline.extend(arc(1.0).into_iter().rev());
            path(&outline, true);
            painter.circle_stroke(g.p(8.0, 8.0), 1.9 * g.scale, stroke);
            if icon == Icon::EyeOff {
                capsule((2.5, 13.5), (13.5, 2.5));
            }
        }
        Icon::Lock | Icon::Unlock => {
            round_rect(g.rect(3.5, 7.5, 12.5, 14.0), 1.5);
            // The shackle: a half circle on two legs; unlocked, the right leg lifts out.
            let right = if icon == Icon::Lock { 7.5 } else { 5.0 };
            let mut shackle = vec![(5.5, 7.5)];
            shackle.extend((0..=8).map(|i| {
                let a = std::f32::consts::PI * (1.0 + i as f32 / 8.0);
                (8.0 + 2.5 * a.cos(), 5.0 + 2.5 * a.sin())
            }));
            shackle.push((10.5, right));
            path(&shackle, false);
        }
        Icon::Plus => {
            capsule((8.0, 3.0), (8.0, 13.0));
            capsule((3.0, 8.0), (13.0, 8.0));
        }
        Icon::Minus => capsule((3.0, 8.0), (13.0, 8.0)),
        Icon::Close => {
            capsule((4.5, 4.5), (11.5, 11.5));
            capsule((11.5, 4.5), (4.5, 11.5));
        }
        Icon::Select => path(
            &[
                (4.0, 2.0),
                (4.0, 13.4),
                (6.9, 10.7),
                (9.0, 14.6),
                (10.9, 13.7),
                (8.9, 9.9),
                (12.8, 9.7),
            ],
            true,
        ),
        Icon::Hand => {
            for (x, top, bottom) in [
                (4.6, 6.0, 10.0),
                (7.0, 3.2, 8.6),
                (9.4, 3.6, 8.6),
                (11.8, 5.6, 9.6),
            ] {
                capsule((x, top), (x, bottom));
            }
            path(
                &[
                    (4.6, 10.0),
                    (5.4, 12.6),
                    (7.2, 14.4),
                    (10.4, 14.4),
                    (11.9, 12.8),
                    (11.8, 9.6),
                ],
                false,
            );
        }
        Icon::Fit => {
            for (a, b, c) in [
                ((2.5, 6.0), (2.5, 2.5), (6.0, 2.5)),
                ((10.0, 2.5), (13.5, 2.5), (13.5, 6.0)),
                ((13.5, 10.0), (13.5, 13.5), (10.0, 13.5)),
                ((6.0, 13.5), (2.5, 13.5), (2.5, 10.0)),
            ] {
                path(&[a, b, c], false);
            }
        }
        Icon::Page => {
            path(
                &[
                    (3.5, 1.5),
                    (9.5, 1.5),
                    (12.5, 4.5),
                    (12.5, 14.5),
                    (3.5, 14.5),
                ],
                true,
            );
            path(&[(9.5, 1.5), (9.5, 4.5), (12.5, 4.5)], false);
        }
        Icon::Frame => {
            line((5.5, 1.5), (5.5, 14.5));
            line((10.5, 1.5), (10.5, 14.5));
            line((1.5, 5.5), (14.5, 5.5));
            line((1.5, 10.5), (14.5, 10.5));
        }
        Icon::Text => {
            capsule((3.0, 3.0), (13.0, 3.0));
            capsule((8.0, 3.0), (8.0, 13.5));
        }
        Icon::Component => {
            for (x, y) in [(8.0, 3.6), (3.6, 8.0), (12.4, 8.0), (8.0, 12.4)] {
                let d = 2.3;
                path(&[(x, y - d), (x + d, y), (x, y + d), (x - d, y)], true);
            }
        }
        Icon::Instance => path(&[(8.0, 2.0), (14.0, 8.0), (8.0, 14.0), (2.0, 8.0)], true),
        Icon::Group => {
            let pts = g.ps(&[
                (2.5, 2.5),
                (13.5, 2.5),
                (13.5, 13.5),
                (2.5, 13.5),
                (2.5, 2.5),
            ]);
            painter.extend(Shape::dashed_line(
                &pts,
                stroke,
                2.2 * g.scale,
                1.6 * g.scale,
            ));
        }
        Icon::Rect => round_rect(g.rect(2.5, 3.5, 13.5, 12.5), 1.5),
        Icon::Ellipse => {
            painter.circle_stroke(g.p(8.0, 8.0), 5.6 * g.scale, stroke);
        }
        Icon::Vector => {
            painter.add(CubicBezierShape::from_points_stroke(
                [
                    g.p(2.8, 12.5),
                    g.p(5.0, 2.0),
                    g.p(11.0, 14.0),
                    g.p(13.2, 3.5),
                ],
                false,
                Color32::TRANSPARENT,
                stroke,
            ));
            painter.circle_filled(g.p(2.8, 12.5), 1.5 * g.scale, color);
            painter.circle_filled(g.p(13.2, 3.5), 1.5 * g.scale, color);
        }
        Icon::Pencil => path(
            &[
                (3.0, 13.0),
                (5.0, 11.0),
                (11.5, 4.5),
                (13.5, 6.5),
                (7.0, 13.0),
            ],
            true,
        ),
        Icon::Line => capsule((3.0, 13.0), (13.0, 3.0)),
        Icon::Section => path(
            &[
                (2.0, 14.0),
                (2.0, 2.5),
                (7.0, 2.5),
                (8.0, 5.0),
                (14.0, 5.0),
                (14.0, 14.0),
            ],
            true,
        ),
        Icon::Slice => {
            round_rect(g.rect(2.5, 2.5, 13.5, 13.5), 1.0);
            line((2.5, 13.5), (13.5, 2.5));
        }
        Icon::Image => {
            round_rect(g.rect(2.0, 3.0, 14.0, 13.0), 1.5);
            path(
                &[
                    (2.5, 12.0),
                    (6.5, 8.0),
                    (9.5, 11.0),
                    (11.0, 9.5),
                    (13.5, 12.0),
                ],
                false,
            );
            painter.circle_filled(g.p(10.8, 6.0), 1.3 * g.scale, color);
        }
        Icon::Dot => {
            painter.circle_filled(g.p(8.0, 8.0), 1.8 * g.scale, color);
        }
        Icon::Gear => {
            painter.circle_stroke(g.p(8.0, 8.0), 4.4 * g.scale, stroke);
            painter.circle_stroke(g.p(8.0, 8.0), 1.8 * g.scale, stroke);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let (s, c) = a.sin_cos();
                capsule(
                    (8.0 + c * 4.6, 8.0 + s * 4.6),
                    (8.0 + c * 6.6, 8.0 + s * 6.6),
                );
            }
        }
        Icon::Keyboard => {
            round_rect(g.rect(1.5, 4.0, 14.5, 12.5), 2.0);
            for (y, xs) in [(6.6, [4.2, 6.4, 8.6, 10.8]), (8.6, [5.2, 7.4, 9.6, 11.8])] {
                for x in xs {
                    painter.circle_filled(g.p(x, y), 0.75 * g.scale, color);
                }
            }
            capsule((5.5, 10.6), (10.5, 10.6));
        }
        Icon::Sparkle => {
            path(
                &[
                    (7.5, 1.5),
                    (8.9, 6.1),
                    (13.5, 7.5),
                    (8.9, 8.9),
                    (7.5, 13.5),
                    (6.1, 8.9),
                    (1.5, 7.5),
                    (6.1, 6.1),
                ],
                true,
            );
            capsule((13.0, 11.0), (13.0, 14.0));
            capsule((11.5, 12.5), (14.5, 12.5));
        }
        Icon::Info => {
            painter.circle_stroke(g.p(8.0, 8.0), 6.2 * g.scale, stroke);
            painter.circle_filled(g.p(8.0, 4.9), 0.95 * g.scale, color);
            capsule((8.0, 7.3), (8.0, 11.4));
        }
        Icon::Grid => {
            for (x, y) in [(2.0, 2.0), (9.0, 2.0), (2.0, 9.0), (9.0, 9.0)] {
                round_rect(g.rect(x, y, x + 5.0, y + 5.0), 1.3);
            }
        }
        Icon::List => {
            for y in [3.5, 8.0, 12.5] {
                painter.circle_filled(g.p(2.6, y), 0.95 * g.scale, color);
                capsule((5.5, y), (14.0, y));
            }
        }
        Icon::Play => path(&[(5.0, 3.0), (13.0, 8.0), (5.0, 13.0)], true),
        Icon::Pause => {
            capsule((5.5, 3.5), (5.5, 12.5));
            capsule((10.5, 3.5), (10.5, 12.5));
        }
        Icon::Restart => {
            // Most of a circle, open at the top right, with an arrowhead at its end.
            let c = g.p(8.0, 8.5);
            let r = 5.2 * g.scale;
            let points: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let a = (-50.0 + 290.0 * i as f32 / 24.0).to_radians();
                    c + vec2(a.cos(), a.sin()) * r
                })
                .collect();
            painter.add(Shape::line(points, stroke));
            path(&[(9.6, 1.6), (12.2, 4.4), (8.6, 5.2)], false);
        }
        // The app's chevron, pointing down.
        Icon::Chevron => chevron(painter, rect, color, 1.0),
        Icon::AlignLeft => {
            line((2.5, 2.0), (2.5, 14.0));
            round_rect(g.rect(4.5, 4.0, 12.5, 7.0), 0.8);
            round_rect(g.rect(4.5, 9.0, 9.5, 12.0), 0.8);
        }
        Icon::AlignRight => {
            line((13.5, 2.0), (13.5, 14.0));
            round_rect(g.rect(3.5, 4.0, 11.5, 7.0), 0.8);
            round_rect(g.rect(6.5, 9.0, 11.5, 12.0), 0.8);
        }
        Icon::AlignHCenter => {
            line((8.0, 2.0), (8.0, 14.0));
            round_rect(g.rect(3.0, 4.0, 13.0, 7.0), 0.8);
            round_rect(g.rect(5.0, 9.0, 11.0, 12.0), 0.8);
        }
        Icon::AlignTop => {
            line((2.0, 2.5), (14.0, 2.5));
            round_rect(g.rect(4.5, 4.5, 7.5, 11.0), 0.8);
            round_rect(g.rect(8.5, 4.5, 11.5, 8.0), 0.8);
        }
        Icon::AlignVCenter => {
            line((2.0, 8.0), (14.0, 8.0));
            round_rect(g.rect(4.5, 3.0, 7.5, 13.0), 0.8);
            round_rect(g.rect(8.5, 5.0, 11.5, 11.0), 0.8);
        }
        Icon::AlignBottom => {
            line((2.0, 13.5), (14.0, 13.5));
            round_rect(g.rect(4.5, 5.0, 7.5, 12.0), 0.8);
            round_rect(g.rect(8.5, 8.0, 11.5, 12.0), 0.8);
        }
        Icon::Layers => {
            path(&[(8.0, 2.5), (14.0, 5.5), (8.0, 8.5), (2.0, 5.5)], true);
            path(&[(2.0, 8.5), (8.0, 11.5), (14.0, 8.5)], false);
            path(&[(2.0, 11.5), (8.0, 14.5), (14.0, 11.5)], false);
        }
        Icon::Boolean => {
            painter.circle_stroke(g.p(6.0, 8.0), 4.2 * g.scale, stroke);
            painter.circle_stroke(g.p(10.0, 8.0), 4.2 * g.scale, stroke);
        }
        Icon::Duplicate => {
            round_rect(g.rect(2.5, 5.5, 10.5, 13.5), 1.5);
            path(
                &[
                    (5.5, 5.5),
                    (5.5, 2.5),
                    (13.5, 2.5),
                    (13.5, 10.5),
                    (10.5, 10.5),
                ],
                false,
            );
        }
        Icon::Copy => {
            round_rect(g.rect(3.0, 3.0, 13.0, 14.0), 1.5);
            round_rect(g.rect(6.0, 1.5, 10.0, 4.5), 1.0);
        }
        Icon::Trash => {
            line((2.5, 4.0), (13.5, 4.0));
            path(&[(6.0, 4.0), (6.0, 2.5), (10.0, 2.5), (10.0, 4.0)], false);
            path(&[(4.0, 4.0), (4.8, 13.5), (11.2, 13.5), (12.0, 4.0)], false);
        }
        Icon::FlipH => {
            line((8.0, 2.0), (8.0, 14.0));
            path(&[(6.5, 4.0), (2.5, 8.0), (6.5, 12.0)], true);
            path(&[(9.5, 4.0), (13.5, 8.0), (9.5, 12.0)], true);
        }
        Icon::FlipV => {
            line((2.0, 8.0), (14.0, 8.0));
            path(&[(4.0, 6.5), (8.0, 2.5), (12.0, 6.5)], true);
            path(&[(4.0, 9.5), (8.0, 13.5), (12.0, 9.5)], true);
        }
        Icon::Check => path(&[(3.0, 8.5), (6.5, 12.0), (13.0, 4.5)], false),
        Icon::Move => {
            line((8.0, 1.5), (8.0, 14.5));
            line((1.5, 8.0), (14.5, 8.0));
            path(&[(6.0, 3.5), (8.0, 1.5), (10.0, 3.5)], false);
            path(&[(6.0, 12.5), (8.0, 14.5), (10.0, 12.5)], false);
            path(&[(3.5, 6.0), (1.5, 8.0), (3.5, 10.0)], false);
            path(&[(12.5, 6.0), (14.5, 8.0), (12.5, 10.0)], false);
        }
        Icon::Resize => {
            round_rect(g.rect(2.5, 5.5, 10.5, 13.5), 1.5);
            path(&[(8.5, 2.5), (13.5, 2.5), (13.5, 7.5)], false);
            line((13.5, 2.5), (9.5, 6.5));
        }
        Icon::Drop => {
            path(&[(8.0, 1.8), (12.2, 7.4), (12.2, 10.0)], false);
            path(&[(8.0, 1.8), (3.8, 7.4), (3.8, 10.0)], false);
            let c = g.p(8.0, 10.0);
            let pts: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = std::f32::consts::PI * i as f32 / 16.0;
                    c + vec2(a.cos(), a.sin()) * 4.2 * g.scale
                })
                .collect();
            painter.add(Shape::line(pts, stroke));
        }
        Icon::Fill => {
            round_rect(g.rect(2.5, 2.5, 13.5, 13.5), 3.0);
            painter.rect_filled(
                g.rect(4.5, 4.5, 11.5, 11.5),
                CornerRadius::same((1.5 * g.scale) as u8),
                color,
            );
        }
        Icon::StrokeBox => {
            let thick = Stroke::new((2.2 * g.scale).max(1.5), color);
            painter.rect_stroke(
                g.rect(3.0, 3.0, 13.0, 13.0),
                CornerRadius::same((3.0 * g.scale) as u8),
                thick,
                StrokeKind::Middle,
            );
        }
        Icon::Variable => {
            path(
                &[
                    (6.0, 2.5),
                    (4.0, 2.5),
                    (4.0, 6.5),
                    (2.5, 8.0),
                    (4.0, 9.5),
                    (4.0, 13.5),
                    (6.0, 13.5),
                ],
                false,
            );
            path(
                &[
                    (10.0, 2.5),
                    (12.0, 2.5),
                    (12.0, 6.5),
                    (13.5, 8.0),
                    (12.0, 9.5),
                    (12.0, 13.5),
                    (10.0, 13.5),
                ],
                false,
            );
        }
        Icon::AutoLayout => {
            round_rect(g.rect(2.0, 2.0, 14.0, 14.0), 2.5);
            round_rect(g.rect(4.5, 4.5, 7.0, 11.5), 0.8);
            round_rect(g.rect(9.0, 4.5, 11.5, 9.0), 0.8);
        }
        Icon::Constraints => {
            round_rect(g.rect(5.0, 5.0, 11.0, 11.0), 1.5);
            line((8.0, 1.5), (8.0, 5.0));
            line((8.0, 11.0), (8.0, 14.5));
            line((1.5, 8.0), (5.0, 8.0));
            line((11.0, 8.0), (14.5, 8.0));
        }
        Icon::Export => {
            path(&[(3.0, 9.0), (3.0, 13.5), (13.0, 13.5), (13.0, 9.0)], false);
            line((8.0, 2.0), (8.0, 10.0));
            path(&[(5.0, 5.0), (8.0, 2.0), (11.0, 5.0)], false);
        }
        Icon::Opacity => {
            painter.circle_stroke(g.p(8.0, 8.0), 5.5 * g.scale, stroke);
            let pts: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 16.0;
                    g.p(8.0, 8.0) + vec2(a.cos(), a.sin()) * 5.5 * g.scale
                })
                .collect();
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Corner => {
            let pts: Vec<Pos2> = (0..=10)
                .map(|i| {
                    let a = std::f32::consts::PI + std::f32::consts::FRAC_PI_2 * i as f32 / 10.0;
                    g.p(12.0, 12.0) + vec2(a.cos(), a.sin()) * 8.0 * g.scale
                })
                .collect();
            painter.add(Shape::line(pts, stroke));
        }
        Icon::Blur => {
            painter.circle_stroke(g.p(8.0, 8.0), 5.5 * g.scale, stroke);
            painter.circle_stroke(g.p(8.0, 8.0), 2.5 * g.scale, stroke);
        }
        Icon::ArrowDown => {
            line((8.0, 2.5), (8.0, 13.5));
            path(&[(4.5, 10.0), (8.0, 13.5), (11.5, 10.0)], false);
        }
        Icon::ArrowRight => {
            line((2.5, 8.0), (13.5, 8.0));
            path(&[(10.0, 4.5), (13.5, 8.0), (10.0, 11.5)], false);
        }
        Icon::Wrap => {
            line((2.5, 4.0), (13.5, 4.0));
            path(&[(13.5, 4.0), (13.5, 9.0), (4.0, 9.0)], false);
            path(&[(6.5, 6.5), (4.0, 9.0), (6.5, 11.5)], false);
        }
        Icon::TextLeft => {
            line((2.5, 3.5), (13.5, 3.5));
            line((2.5, 6.5), (9.5, 6.5));
            line((2.5, 9.5), (13.5, 9.5));
            line((2.5, 12.5), (8.5, 12.5));
        }
        Icon::TextCenter => {
            line((2.5, 3.5), (13.5, 3.5));
            line((4.5, 6.5), (11.5, 6.5));
            line((2.5, 9.5), (13.5, 9.5));
            line((5.0, 12.5), (11.0, 12.5));
        }
        Icon::TextRight => {
            line((2.5, 3.5), (13.5, 3.5));
            line((6.5, 6.5), (13.5, 6.5));
            line((2.5, 9.5), (13.5, 9.5));
            line((7.5, 12.5), (13.5, 12.5));
        }
        Icon::TextJustify => {
            line((2.5, 3.5), (13.5, 3.5));
            line((2.5, 6.5), (13.5, 6.5));
            line((2.5, 9.5), (13.5, 9.5));
            line((2.5, 12.5), (13.5, 12.5));
        }
        Icon::Undo => {
            path(&[(5.5, 3.0), (2.5, 6.0), (5.5, 9.0)], false);
            path(&[(2.5, 6.0), (9.0, 6.0), (13.0, 8.5), (13.0, 12.5)], false);
        }
        Icon::Redo => {
            path(&[(10.5, 3.0), (13.5, 6.0), (10.5, 9.0)], false);
            path(&[(13.5, 6.0), (7.0, 6.0), (3.0, 8.5), (3.0, 12.5)], false);
        }
        Icon::Clock => {
            painter.circle_stroke(g.p(8.0, 8.0), 6.0 * g.scale, stroke);
            path(&[(8.0, 4.5), (8.0, 8.0), (10.5, 9.5)], false);
        }
        Icon::Star => path(
            &[
                (8.0, 1.5),
                (9.53, 5.9),
                (14.18, 5.99),
                (10.47, 8.8),
                (11.82, 13.26),
                (8.0, 10.6),
                (4.18, 13.26),
                (5.53, 8.8),
                (1.82, 5.99),
                (6.47, 5.9),
            ],
            true,
        ),
        Icon::Polygon => path(
            &[
                (8.0, 2.0),
                (13.2, 5.0),
                (13.2, 11.0),
                (8.0, 14.0),
                (2.8, 11.0),
                (2.8, 5.0),
            ],
            true,
        ),
        Icon::Link => {
            round_rect(g.rect(1.5, 5.5, 9.0, 10.5), 2.5);
            round_rect(g.rect(7.0, 5.5, 14.5, 10.5), 2.5);
        }
        Icon::Warning => {
            path(&[(8.0, 2.0), (14.5, 13.5), (1.5, 13.5)], true);
            capsule((8.0, 6.2), (8.0, 9.4));
            painter.circle_filled(g.p(8.0, 11.6), 0.95 * g.scale, color);
        }
    }
}

/// A chevron in `rect`: pointing right at `turn` 0, down at 1 (in between while it rotates).
pub fn chevron(painter: &Painter, rect: Rect, color: Color32, turn: f32) {
    let g = Grid::new(rect);
    let angle = turn * std::f32::consts::FRAC_PI_2;
    let (sin, cos) = angle.sin_cos();
    let c = g.p(8.0, 8.0);
    let rot = |x: f32, y: f32| {
        let v = vec2(x - 8.0, y - 8.0) * g.scale;
        c + vec2(v.x * cos - v.y * sin, v.x * sin + v.y * cos)
    };
    let stroke = Stroke::new((1.4 * g.scale).max(1.0), color);
    painter.add(Shape::line(
        vec![rot(6.0, 3.5), rot(10.5, 8.0), rot(6.0, 12.5)],
        stroke,
    ));
}

/// The keyboard focus ring: an accent outline just inside `rect` while `response` has focus
/// (Tab, or a screen reader moving to it; a click does not focus egui widgets).
pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(radius),
            Stroke::new(2.0, theme::of(ui).focus),
            StrokeKind::Inside,
        );
    }
}

/// Hover fill and press dip for a custom-painted widget: returns `(hover 0..1, press 0..1)`.
/// Also draws its focus ring ([`focus_ring`]).
pub fn feedback(ui: &Ui, response: &Response) -> (f32, f32) {
    focus_ring(ui, response, response.rect, 8);
    let ctx = ui.ctx();
    let hover = ctx.animate_bool_with_time(
        response.id.with("hover"),
        response.hovered() && ui.is_enabled(),
        0.12,
    );
    let press = anim::spring(
        ctx,
        response.id.with("press"),
        if response.is_pointer_button_down_on() {
            1.0
        } else {
            0.0
        },
        Spring::BOUNCY,
    );
    (hover, press.clamp(-0.5, 1.5))
}

/// A square icon button with a tooltip and an accessible `label`. Hover fades a soft fill in,
/// a press dips it, and `selected` keeps it lit. Screen readers hear a plain button; one of a
/// set of choices says so with [`choice_button`].
pub fn button(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> Response {
    sized_button(ui, icon, label, selected, 28.0)
}

pub fn sized_button(ui: &mut Ui, icon: Icon, label: &str, selected: bool, side: f32) -> Response {
    raw_button(ui, icon, label, selected, side).on_hover_text(label)
}

/// [`sized_button`] without the tooltip (for a button that opens a menu).
pub fn raw_button(ui: &mut Ui, icon: Icon, label: &str, selected: bool, side: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    crate::a11y::author(&response, format!("button.{}", crate::a11y::slug(label)));
    if ui.is_rect_visible(rect) {
        let p = theme::of(ui);
        let (hover, press) = feedback(ui, &response);
        let r = rect.shrink(press * 1.5);
        let fill = if selected {
            p.selected
        } else {
            p.hover.gamma_multiply(hover)
        };
        ui.painter().rect_filled(r, CornerRadius::same(8), fill);
        let color = if selected {
            p.text
        } else {
            p.text_dim.lerp_to_gamma(p.text, hover)
        };
        let color = if ui.is_enabled() { color } else { p.text_faint };
        let icon_rect = Rect::from_center_size(r.center(), vec2(16.0, 16.0) * (r.width() / side));
        paint(ui.painter(), icon, icon_rect, color);
    }
    response
}

/// [`button`] that is one of a set of choices (the Recents grid or list, a space's icon):
/// screen readers hear a radio button and whether it is the chosen one.
pub fn choice_button(ui: &mut Ui, icon: Icon, label: &str, on: bool, side: f32) -> Response {
    let response = sized_button(ui, icon, label, on, side);
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, label));
    response
}

/// Paints the `selected` / hover background of a row: an Arc-style pill.
pub fn row_fill(ui: &Ui, rect: Rect, hover: f32, selected: bool) {
    let p = theme::of(ui);
    let fill = if selected {
        p.selected
    } else {
        p.hover.gamma_multiply(hover)
    };
    if fill.a() > 0 {
        ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn the_grid_centres_the_icon_in_a_wide_rect() {
        let g = Grid::new(Rect::from_min_size(pos2(0.0, 0.0), vec2(64.0, 32.0)));
        assert_eq!(g.p(0.0, 0.0), pos2(16.0, 0.0));
        assert_eq!(g.p(16.0, 16.0), pos2(48.0, 32.0));
    }
}
