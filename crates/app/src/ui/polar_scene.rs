use gpui::{
    Bounds, Path, PathBuilder, Pixels, Point, Rgba, Window, canvas, fill, point, prelude::*, px,
    size,
};

use crate::theme;

const SHARE_OF_PAGE: f32 = 0.34;
const TALLEST: f32 = 360.;
const DRAWN_HEIGHT: f32 = 240.;
const WATERLINE: f32 = 142.;
const CORNER: f32 = 3.;

type Outline = &'static [(f32, f32)];

struct Berg {
    across: f32,
    ice: Outline,
    shade: Outline,
    reflection: &'static [Streak],
}

struct Streak {
    center: f32,
    depth: f32,
    length: f32,
}

const fn streak(center: f32, depth: f32, length: f32) -> Streak {
    Streak {
        center,
        depth,
        length,
    }
}

const STREAK_THICKNESS: f32 = 4.;

const SUN_ACROSS: f32 = 0.68;
const SUN_HEIGHT: f32 = 42.;
const SUN_RADIUS: f32 = 34.;
const SUN_GLINTS: &[Streak] = &[
    streak(0., 16., 58.),
    streak(5., 28., 36.),
    streak(-3., 40., 18.),
];

const RANGE_WIDTH: f32 = 960.;
const RANGE: Outline = &[
    (0., 20.),
    (70., 26.),
    (112., 44.),
    (150., 30.),
    (214., 34.),
    (262., 62.),
    (290., 50.),
    (330., 24.),
    (420., 18.),
    (486., 28.),
    (520., 22.),
    (610., 20.),
    (664., 40.),
    (700., 34.),
    (742., 56.),
    (796., 28.),
    (880., 24.),
];

const BERGS: &[Berg] = &[
    Berg {
        across: 0.19,
        ice: &[
            (-88., 0.),
            (-72., 34.),
            (-46., 60.),
            (-16., 126.),
            (4., 110.),
            (24., 66.),
            (46., 76.),
            (68., 38.),
            (90., 0.),
        ],
        shade: &[
            (-88., 0.),
            (-72., 34.),
            (-46., 60.),
            (-16., 126.),
            (-22., 82.),
            (-4., 48.),
            (-20., 22.),
            (-10., 0.),
        ],
        reflection: &[
            streak(0., 14., 158.),
            streak(-8., 27., 112.),
            streak(-3., 40., 74.),
            streak(-10., 53., 38.),
        ],
    },
    Berg {
        across: 0.87,
        ice: &[
            (-66., 0.),
            (-56., 38.),
            (-20., 48.),
            (28., 42.),
            (48., 28.),
            (62., 0.),
        ],
        shade: &[
            (-66., 0.),
            (-56., 38.),
            (-20., 48.),
            (-30., 20.),
            (-16., 0.),
        ],
        reflection: &[
            streak(-2., 14., 108.),
            streak(4., 27., 66.),
            streak(-1., 40., 30.),
        ],
    },
    Berg {
        across: 0.46,
        ice: &[(-26., 0.), (-14., 11.), (8., 14.), (20., 6.), (30., 0.)],
        shade: &[(-26., 0.), (-14., 11.), (8., 14.), (-4., 0.)],
        reflection: &[streak(2., 14., 40.), streak(-2., 27., 16.)],
    },
];

#[derive(Clone, Copy)]
struct Stage {
    page: Bounds<Pixels>,
    scale: f32,
    waterline: Pixels,
}

impl Stage {
    fn fit(page: Bounds<Pixels>) -> Self {
        let height = (page.size.height * SHARE_OF_PAGE).min(px(TALLEST));
        let scale = height / px(DRAWN_HEIGHT);
        Stage {
            page,
            scale,
            waterline: page.bottom() - px((DRAWN_HEIGHT - WATERLINE) * scale),
        }
    }

    fn across(&self, share: f32) -> Pixels {
        self.page.left() + self.page.size.width * share
    }

    fn place(&self, middle: Pixels, (x, height): (f32, f32)) -> Point<Pixels> {
        point(
            middle + px(x * self.scale),
            self.waterline - px(height * self.scale),
        )
    }

    fn paint_outline(&self, middle: Pixels, outline: Outline, color: Rgba, window: &mut Window) {
        let corners: Vec<_> = outline
            .iter()
            .map(|corner| self.place(middle, *corner))
            .collect();
        if let Some(path) = rounded(&corners, px(CORNER * self.scale)) {
            window.paint_path(path, color);
        }
    }

    fn paint_streaks(&self, middle: Pixels, streaks: &[Streak], color: Rgba, window: &mut Window) {
        for streak in streaks {
            let start = self.place(middle, (streak.center - streak.length / 2., -streak.depth));
            let thickness = px(STREAK_THICKNESS * self.scale);
            let line = Bounds::new(start, size(px(streak.length * self.scale), thickness));
            window.paint_quad(fill(line, color).corner_radii(thickness / 2.));
        }
    }

    fn paint_sun(&self, window: &mut Window) {
        let radius = px(SUN_RADIUS * self.scale);
        let center = self.place(self.across(SUN_ACROSS), (0., SUN_HEIGHT));
        let disk = Bounds::centered_at(center, size(radius * 2., radius * 2.));
        window.paint_quad(fill(disk, theme::scene_sun()).corner_radii(radius));
    }

    fn paint_range(&self, window: &mut Window) {
        let width = px(RANGE_WIDTH * self.scale);
        let copies = (self.page.size.width / width).ceil() as usize + 1;
        let foot = |x| point(x, self.waterline);
        let ridge = (0..copies).flat_map(|copy| {
            let start = self.page.left() + width * copy as f32;
            RANGE.iter().map(move |corner| self.place(start, *corner))
        });
        let corners: Vec<_> = std::iter::once(foot(self.page.left()))
            .chain(ridge)
            .chain([foot(self.page.left() + width * copies as f32)])
            .collect();
        if let Some(path) = rounded(&corners, px(CORNER * self.scale)) {
            window.paint_path(path, theme::scene_range());
        }
    }

    fn paint_water(&self, window: &mut Window) {
        let water = Bounds::from_corners(
            point(self.page.left(), self.waterline),
            self.page.bottom_right(),
        );
        window.paint_quad(fill(water, theme::scene_water()));
    }

    fn paint(&self, window: &mut Window) {
        self.paint_sun(window);
        self.paint_range(window);
        self.paint_water(window);
        self.paint_streaks(
            self.across(SUN_ACROSS),
            SUN_GLINTS,
            theme::scene_sun(),
            window,
        );
        for berg in BERGS {
            let middle = self.across(berg.across);
            self.paint_outline(middle, berg.ice, theme::scene_ice(), window);
            self.paint_outline(middle, berg.shade, theme::scene_shade(), window);
            self.paint_streaks(middle, berg.reflection, theme::scene_ice(), window);
        }
    }
}

fn rounded(corners: &[Point<Pixels>], radius: Pixels) -> Option<Path> {
    let toward = |from: Point<Pixels>, to: Point<Pixels>| {
        let gap = to - from;
        let length = px(gap.magnitude() as f32);
        let share = (radius / length).min(0.5);
        from + point(gap.x * share, gap.y * share)
    };
    let count = corners.len();
    let mut path = PathBuilder::fill();
    for (index, corner) in corners.iter().enumerate() {
        let before = corners[(index + count - 1) % count];
        let after = corners[(index + 1) % count];
        let entry = toward(*corner, before);
        match index {
            0 => path.move_to(entry),
            _ => path.line_to(entry),
        }
        path.curve_to(toward(*corner, after), *corner);
    }
    path.close();
    path.build().ok()
}

pub fn polar_scene() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |page, _, window, _| Stage::fit(page).paint(window),
    )
    .absolute()
    .inset_0()
}
