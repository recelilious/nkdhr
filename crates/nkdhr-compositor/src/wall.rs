//! The compositor-owned Super wall and its output-local layout.

use std::cell::{OnceCell, RefCell};
use std::convert::Infallible;

use fontdue::{Font, FontSettings};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::element::memory::{
    MemoryRenderBuffer, MemoryRenderBufferRenderElement,
};
use smithay::backend::renderer::{ImportMem, Renderer};
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Tab {
    #[default]
    Home,
    Applications,
    Files,
    Workspaces,
    System,
}

impl Tab {
    const ALL: [Self; 5] = [
        Self::Home,
        Self::Applications,
        Self::Files,
        Self::Workspaces,
        Self::System,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Applications => "Applications",
            Self::Files => "Files",
            Self::Workspaces => "Workspaces",
            Self::System => "System",
        }
    }
}

#[derive(Default)]
pub struct Wall {
    open: bool,
    tab: Tab,
    fonts: OnceCell<Fonts>,
    frame: RefCell<Option<Frame>>,
}

impl Wall {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.tab = Tab::Home;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn select(&mut self, tab: Tab) {
        if self.open {
            self.tab = tab;
        }
    }

    pub fn step(&mut self, direction: i32) {
        let current = self.tab as i32;
        let count = Tab::ALL.len() as i32;
        let next = (current + direction.rem_euclid(count)).rem_euclid(count);
        self.select(Tab::ALL[next as usize]);
    }

    pub fn tab_at(&self, point: Point<f64, Logical>, size: Size<i32, Logical>) -> Option<Tab> {
        self.open.then(|| Layout::new(size)).and_then(|layout| {
            Tab::ALL
                .into_iter()
                .enumerate()
                .find_map(|(index, tab)| layout.tab(index).to_f64().contains(point).then_some(tab))
        })
    }

    pub fn render<R: Renderer + ImportMem>(
        &self,
        renderer: &mut R,
        size: Size<i32, Logical>,
        scale: f64,
    ) -> Option<MemoryRenderBufferRenderElement<R>>
    where
        R::TextureId: Clone + Send + 'static,
    {
        if !self.open || size.is_empty() {
            return None;
        }
        let mut frame = self.frame.borrow_mut();
        let key = FrameKey {
            size,
            scale,
            tab: self.tab,
        };
        if !frame.as_ref().is_some_and(|frame| frame.key == key) {
            *frame = Some(Frame::new(key, self.fonts.get_or_init(Fonts::load)));
        }
        let frame = frame.as_ref()?;
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            (0.0, 0.0),
            &frame.buffer,
            None,
            Some(Rectangle::from_size(frame.extent.to_f64())),
            Some(size),
            Kind::Unspecified,
        )
        .ok()
    }
}

#[derive(Clone, Copy, PartialEq)]
struct FrameKey {
    size: Size<i32, Logical>,
    scale: f64,
    tab: Tab,
}

struct Frame {
    key: FrameKey,
    extent: Size<i32, Logical>,
    buffer: MemoryRenderBuffer,
}

impl Frame {
    fn new(key: FrameKey, fonts: &Fonts) -> Self {
        let extent: Size<i32, Physical> = key.size.to_f64().to_physical(key.scale).to_i32_round();
        let extent = (extent.w.max(1), extent.h.max(1)).into();
        let mut buffer =
            MemoryRenderBuffer::new(Fourcc::Abgr8888, extent, 1, Transform::Normal, None);
        let update: Result<(), Infallible> = buffer.render().draw(|pixels| {
            let mut paint = Paint {
                pixels,
                extent,
                scale: key.scale,
                fonts,
            };
            paint.wall(Layout::new(key.size), key.tab);
            Ok(vec![Rectangle::from_size(extent)])
        });
        match update {
            Ok(()) => {}
            Err(never) => match never {},
        }
        Self {
            key,
            extent: (extent.w, extent.h).into(),
            buffer,
        }
    }
}

type Rect = Rectangle<i32, Logical>;

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect::new((x, y).into(), (width.max(0), height.max(0)).into())
}

fn inset(area: Rect, amount: i32) -> Rect {
    rect(
        area.loc.x + amount,
        area.loc.y + amount,
        area.size.w - amount * 2,
        area.size.h - amount * 2,
    )
}

struct Layout {
    header: Rect,
    gallery: Rect,
    seam: Rect,
    tabs: Rect,
}

impl Layout {
    fn new(size: Size<i32, Logical>) -> Self {
        let margin = (size.w / 24).clamp(8, 56);
        let row_height = (size.h / 13).clamp(26, 56).min(size.h);
        let tabs_width = (size.w - margin * 2).clamp(1, 670);
        let tabs_y = (size.h - margin / 2 - row_height).max(0);
        let tabs = rect((size.w - tabs_width) / 2, tabs_y, tabs_width, row_height);

        let top = (size.h / 10).clamp(12, 62).min(tabs_y);
        let header_height = (size.h / 8).clamp(24, 86).min(tabs_y - top);
        let header = rect(margin, top, size.w - margin * 2, header_height);
        let content_y = top + header_height;
        let content_w = header.size.w;
        let content_h = (tabs_y - content_y - margin / 2).max(0);
        let gap = (margin / 3).clamp(5, 16);
        let (gallery, seam) = if content_w >= 550 {
            let seam_w = (content_w * 27 / 100).clamp(185, 312);
            let gallery_w = content_w - seam_w - gap;
            (
                rect(margin, content_y, gallery_w, content_h),
                rect(margin + gallery_w + gap, content_y, seam_w, content_h),
            )
        } else {
            let seam_h = (content_h / 3).min(104);
            let gallery_h = content_h - seam_h - gap;
            (
                rect(margin, content_y, content_w, gallery_h),
                rect(margin, content_y + gallery_h + gap, content_w, seam_h),
            )
        };
        Self {
            header,
            gallery,
            seam,
            tabs,
        }
    }

    fn tab(&self, index: usize) -> Rect {
        let weights = [15, 24, 13, 24, 17];
        let before: i32 = weights[..index].iter().sum();
        let total: i32 = weights.iter().sum();
        let start = self.tabs.loc.x + self.tabs.size.w * before / total;
        let end = self.tabs.loc.x + self.tabs.size.w * (before + weights[index]) / total;
        rect(start, self.tabs.loc.y, end - start, self.tabs.size.h)
    }
}

type Color = [u8; 4];

const INK: Color = [239, 244, 239, 255];
const MUTED: Color = [166, 187, 183, 255];
const MINT: Color = [160, 239, 205, 255];
const SHADE: Color = [11, 20, 24, 182];
const PANEL: Color = [24, 40, 46, 238];
const RULE: Color = [104, 165, 151, 95];

struct Fonts {
    regular: Option<Font>,
    bold: Option<Font>,
}

impl Fonts {
    fn load() -> Self {
        let find = |paths: &[&str]| {
            paths.iter().find_map(|path| {
                let bytes = std::fs::read(path).ok()?;
                Font::from_bytes(bytes, FontSettings::default()).ok()
            })
        };
        Self {
            regular: find(&[
                "/usr/share/fonts/open-sans/OpenSans-Regular.ttf",
                "/usr/share/fonts/liberation-sans-fonts/LiberationSans-Regular.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ]),
            bold: find(&[
                "/usr/share/fonts/open-sans/OpenSans-Bold.ttf",
                "/usr/share/fonts/liberation-sans-fonts/LiberationSans-Bold.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            ]),
        }
    }
}

struct Paint<'a> {
    pixels: &'a mut [u8],
    extent: Size<i32, Buffer>,
    scale: f64,
    fonts: &'a Fonts,
}

const TILE_COLORS: [Color; 4] = [
    [34, 71, 72, 247],
    [36, 53, 65, 244],
    [44, 61, 63, 245],
    [42, 62, 72, 244],
];

impl Paint<'_> {
    fn wall(&mut self, layout: Layout, tab: Tab) {
        let mut background = [0; 4];
        over(&mut background, SHADE);
        self.pixels.as_chunks_mut::<4>().0.fill(background);
        let title_height = layout.header.size.h;
        self.title(
            layout.header,
            tab.title(),
            45.0_f32.min(title_height as f32 * 0.74),
        );
        self.gallery(layout.gallery, tab);
        self.seam(layout.seam, tab);

        self.rounded(layout.tabs, 19, [14, 27, 32, 247]);
        for (index, item) in Tab::ALL.into_iter().enumerate() {
            let button = layout.tab(index);
            let selected = item == tab;
            if selected {
                self.rounded(inset(button, 4), 15, MINT);
            }
            self.text(
                inset(button, 6),
                item.title(),
                15.0,
                if selected { [16, 56, 46, 255] } else { INK },
                Align::Center,
            );
        }
    }

    fn gallery(&mut self, area: Rect, tab: Tab) {
        if area.size.w < 48 || area.size.h < 44 {
            return;
        }

        match tab {
            Tab::Home => {
                let [lead, left, right] = self.gallery_tiles(area);
                self.tile(lead, Tab::Home, "Pinned", "No pinned items", 0);
                self.tile(
                    left,
                    Tab::Applications,
                    "Recent applications",
                    "No activity yet",
                    1,
                );
                self.tile(right, Tab::Files, "Recent files", "No activity yet", 2);
            }
            Tab::Applications => self.tile(
                area,
                tab,
                "Application catalogue",
                "Installed applications will appear here",
                1,
            ),
            Tab::Files => {
                let [lead, left, right] = self.gallery_tiles(area);
                self.tile(lead, tab, "Places", "No pinned folders", 2);
                self.tile(left, tab, "Recent", "No recent files", 1);
                self.tile(right, tab, "Preview", "No file selected", 3);
            }
            Tab::Workspaces => {
                let [lead, left, right] = self.gallery_tiles(area);
                self.tile(lead, tab, "Desktop", "Current workspace", 0);
                self.tile(
                    left,
                    tab,
                    "Window stack",
                    "Desktop remains visible behind the wall",
                    1,
                );
                self.tile(
                    right,
                    tab,
                    "Workspace overview",
                    "One desktop in this prototype",
                    3,
                );
            }
            Tab::System => {
                let [lead, left, right] = self.gallery_tiles(area);
                self.tile(lead, tab, "Session", "Local desktop", 3);
                self.tile(left, tab, "Displays", "Single-display workspace", 1);
                self.tile(
                    right,
                    tab,
                    "System status",
                    "No status providers connected",
                    2,
                );
            }
        }
    }

    fn gallery_tiles(&self, area: Rect) -> [Rect; 3] {
        let gap = (area.size.w / 100).clamp(4, 10);
        let half = (area.size.w - gap) / 2;
        let top = if area.size.h < 190 {
            (area.size.h - gap) / 2
        } else {
            area.size.h * 3 / 5
        };
        let bottom = area.size.h - top - gap;
        [
            rect(area.loc.x, area.loc.y, area.size.w, top),
            rect(area.loc.x, area.loc.y + top + gap, half, bottom),
            rect(
                area.loc.x + half + gap,
                area.loc.y + top + gap,
                area.size.w - half - gap,
                bottom,
            ),
        ]
    }

    fn tile(&mut self, area: Rect, icon: Tab, title: &str, detail: &str, tone: usize) {
        self.fill(area, TILE_COLORS[tone]);
        if area.size.w < 38 || area.size.h < 25 {
            return;
        }
        let padding = (area.size.w / 14).clamp(7, 27).min(area.size.h / 6);
        let inner = inset(area, padding);
        let detail_height = (inner.size.h / 5).min(24);
        let title_height = (inner.size.h / 3).min(53);
        let title_y = inner.loc.y + inner.size.h - title_height - detail_height;
        let subtitle_y = title_y + title_height;
        if inner.size.h >= 84 {
            let side = (inner.size.h / 3).clamp(25, 73);
            self.icon(rect(inner.loc.x, inner.loc.y, side, side), icon);
        }
        self.title(
            rect(inner.loc.x, title_y, inner.size.w, title_height),
            title,
            28.0,
        );
        self.text(
            rect(inner.loc.x, subtitle_y, inner.size.w, detail_height),
            detail,
            14.0,
            MUTED,
            Align::Start,
        );
    }

    fn seam(&mut self, area: Rect, tab: Tab) {
        if area.size.w < 36 || area.size.h < 23 {
            return;
        }

        self.fill(area, PANEL);
        self.fill(rect(area.loc.x, area.loc.y, 2, area.size.h), RULE);
        let inner = inset(area, (area.size.w / 13).clamp(8, 24).min(area.size.h / 6));
        let (title, first, second) = match tab {
            Tab::Home => (
                "Quick access",
                "Choose a section below.",
                "Use the arrows to move between tabs.",
            ),
            Tab::Applications => ("Application details", "No application selected.", ""),
            Tab::Files => ("File details", "No file selected.", ""),
            Tab::Workspaces => ("Current workspace", "Live desktop", ""),
            Tab::System => ("Local session", "Settings, status and power", ""),
        };
        self.title(
            rect(inner.loc.x, inner.loc.y, inner.size.w, inner.size.h.min(32)),
            title,
            21.0,
        );
        if inner.size.h < 48 {
            return;
        }
        let divider = inner.loc.y + 38;
        self.fill(rect(inner.loc.x, divider, inner.size.w, 1), RULE);
        let start = divider + 10;
        for (index, line) in [first, second].into_iter().enumerate() {
            let y = start + index as i32 * 23;
            let space = inner.loc.y + inner.size.h - y;
            self.text(
                rect(inner.loc.x, y, inner.size.w, space.min(23)),
                line,
                13.5,
                MUTED,
                Align::Start,
            );
        }
    }

    fn icon(&mut self, area: Rect, tab: Tab) {
        let width = area.size.w;
        let unit = width / 8;
        let stroke = (width / 19).max(1);
        let line = [139, 213, 185, 214];
        let block = [117, 198, 173, 176];
        let x = area.loc.x;
        let y = area.loc.y;
        match tab {
            Tab::Home => {
                self.fill(rect(x, y, 4 * unit, 8 * unit), block);
                self.fill(rect(x + 5 * unit, y, 3 * unit, 3 * unit), line);
                self.fill(rect(x + 5 * unit, y + 4 * unit, 3 * unit, 4 * unit), block);
            }
            Tab::Applications => {
                for row in 0..3 {
                    for col in 0..3 {
                        self.fill(
                            rect(x + col * 3 * unit, y + row * 3 * unit, 2 * unit, 2 * unit),
                            block,
                        );
                    }
                }
            }
            Tab::Files => {
                self.fill(rect(x, y + unit, 3 * unit, 2 * unit), line);
                self.outline(rect(x, y + 2 * unit, 8 * unit, 6 * unit), stroke, line);
                self.fill(rect(x + unit, y + 4 * unit, 3 * unit, stroke), block);
            }
            Tab::Workspaces => {
                self.outline(rect(x + unit, y, 7 * unit, 6 * unit), stroke, line);
                self.fill(rect(x, y + 3 * unit, 5 * unit, 4 * unit), block);
            }
            Tab::System => {
                self.outline(rect(x, y + unit, 8 * unit, 5 * unit), stroke, line);
                self.fill(rect(x + 3 * unit, y + 6 * unit, 2 * unit, unit), block);
                self.fill(rect(x + 2 * unit, y + 7 * unit, 4 * unit, stroke), line);
            }
        }
    }

    fn outline(&mut self, area: Rect, stroke: i32, color: Color) {
        let Rect { loc, size } = area;
        let end = loc + size.to_point();
        self.fill(rect(loc.x, loc.y, size.w, stroke), color);
        self.fill(rect(loc.x, end.y - stroke, size.w, stroke), color);
        self.fill(
            rect(loc.x, loc.y + stroke, stroke, size.h - stroke * 2),
            color,
        );
        self.fill(
            rect(end.x - stroke, loc.y + stroke, stroke, size.h - stroke * 2),
            color,
        );
    }

    fn title(&mut self, area: Rect, text: &str, size: f32) {
        self.draw_text(area, text, size, INK, Align::Start, true);
    }

    fn text(&mut self, area: Rect, text: &str, size: f32, color: Color, align: Align) {
        self.draw_text(area, text, size, color, align, false);
    }

    fn draw_text(
        &mut self,
        area: Rect,
        text: &str,
        size: f32,
        color: Color,
        align: Align,
        bold: bool,
    ) {
        if text.is_empty() || area.size.is_empty() {
            return;
        }
        let (left, top, right, bottom) = self.bounds(area);
        let width = (right - left) as f32;
        let height = (bottom - top) as f32;
        let px = (size * self.scale as f32).min(height * 0.88);
        let font =
            if bold { self.fonts.bold.as_ref() } else { None }.or(self.fonts.regular.as_ref());
        if let Some(font) = font {
            let measure = |px| {
                text.chars()
                    .map(|c| font.metrics(c, px).advance_width)
                    .sum::<f32>()
            };
            let px = px.min(px * width / measure(px));
            if px < 5.0 {
                return;
            }
            let Some(line) = font.horizontal_line_metrics(px) else {
                return;
            };
            let advance = measure(px);
            let mut cursor = align.start(left as f32, width, advance);
            let baseline = top as f32 + (height - line.ascent + line.descent) / 2.0 + line.ascent;
            for c in text.chars() {
                let (metrics, mask) = font.rasterize(c, px);
                let x = cursor.round() as i32 + metrics.xmin;
                let y = baseline.round() as i32 - metrics.ymin - metrics.height as i32;
                for (index, alpha) in mask.into_iter().enumerate().filter(|(_, alpha)| *alpha > 0) {
                    let gx = x + (index % metrics.width) as i32;
                    let gy = y + (index / metrics.width) as i32;
                    if gx >= left && gx < right && gy >= top && gy < bottom {
                        self.blend(gx, gy, [color[0], color[1], color[2], alpha]);
                    }
                }
                cursor += metrics.advance_width;
            }
        } else {
            self.bitmap_text((left, top, right, bottom), text, px, color, align);
        }
    }

    fn bitmap_text(
        &mut self,
        bounds: (i32, i32, i32, i32),
        text: &str,
        px: f32,
        color: Color,
        align: Align,
    ) {
        let (left, top, right, bottom) = bounds;
        let columns = text.chars().count() as i32 * 6;
        let pixel = (px as i32 / 7).min((right - left) / columns);
        if pixel < 1 {
            return;
        }
        let start =
            align.start(left as f32, (right - left) as f32, (columns * pixel) as f32) as i32;
        let y = top + (bottom - top - 7 * pixel) / 2;
        for (index, c) in text.chars().enumerate() {
            let x = start + index as i32 * 6 * pixel;
            for (row, bits) in glyph(c).into_iter().enumerate() {
                for column in 0..5 {
                    if bits & (1 << (4 - column)) != 0 {
                        for dy in 0..pixel {
                            self.row(
                                x + column * pixel,
                                x + (column + 1) * pixel,
                                y + row as i32 * pixel + dy,
                                color,
                            );
                        }
                    }
                }
            }
        }
    }

    fn bounds(&self, area: Rect) -> (i32, i32, i32, i32) {
        let left = (f64::from(area.loc.x) * self.scale).round() as i32;
        let top = (f64::from(area.loc.y) * self.scale).round() as i32;
        let right = (f64::from(area.loc.x + area.size.w) * self.scale).round() as i32;
        let bottom = (f64::from(area.loc.y + area.size.h) * self.scale).round() as i32;
        (
            left.clamp(0, self.extent.w),
            top.clamp(0, self.extent.h),
            right.clamp(0, self.extent.w),
            bottom.clamp(0, self.extent.h),
        )
    }

    fn fill(&mut self, area: Rect, color: Color) {
        let (left, top, right, bottom) = self.bounds(area);
        for row in top..bottom {
            self.row(left, right, row, color);
        }
    }

    fn rounded(&mut self, area: Rect, radius: i32, color: Color) {
        let (left, top, right, bottom) = self.bounds(area);
        let radius = (f64::from(radius) * self.scale)
            .round()
            .min(f64::from((right - left).min(bottom - top)) / 2.0);
        for row in top..bottom {
            let edge = (row - top).min(bottom - row - 1);
            let distance = (radius - f64::from(edge) - 0.5).max(0.0);
            let indent = (radius - (radius * radius - distance * distance).sqrt()).round() as i32;
            self.row(left + indent, right - indent, row, color);
        }
    }

    fn row(&mut self, left: i32, right: i32, y: i32, color: Color) {
        let row = y as usize * self.extent.w as usize;
        let bytes = &mut self.pixels[(row + left as usize) * 4..(row + right as usize) * 4];
        for pixel in bytes.as_chunks_mut::<4>().0 {
            over(pixel, color);
        }
    }

    fn blend(&mut self, x: i32, y: i32, color: Color) {
        let index = (y as usize * self.extent.w as usize + x as usize) * 4;
        over(&mut self.pixels[index..index + 4], color);
    }
}

fn over(pixel: &mut [u8], color: Color) {
    if color[3] == 255 {
        pixel.copy_from_slice(&color);
        return;
    }
    let alpha = u16::from(color[3]);
    let remain = 255 - alpha;
    for channel in 0..3 {
        pixel[channel] =
            ((u16::from(color[channel]) * alpha + u16::from(pixel[channel]) * remain + 127) / 255)
                as u8;
    }
    pixel[3] = (alpha + (u16::from(pixel[3]) * remain + 127) / 255) as u8;
}

#[derive(Clone, Copy)]
enum Align {
    Start,
    Center,
}

impl Align {
    fn start(self, left: f32, width: f32, advance: f32) -> f32 {
        match self {
            Self::Start => left,
            Self::Center => left + (width - advance) / 2.0,
        }
    }
}

/// Bitmap letters keep the built-in wall legible on a minimal installation
/// before a system font has been installed.
fn glyph(character: char) -> [u8; 7] {
    match character.to_ascii_uppercase() {
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [14, 17, 16, 23, 17, 17, 15],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'J' => [7, 2, 2, 2, 2, 18, 12],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 25, 21, 19, 17, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 21, 10],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        '.' => [0, 0, 0, 0, 0, 6, 6],
        '-' => [0, 0, 0, 14, 0, 0, 0],
        ',' => [0, 0, 0, 0, 0, 6, 4],
        _ => [0; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_uses_the_drawn_tabs_and_reopening_selects_home() {
        let mut wall = Wall::default();
        let size = (1280, 800).into();
        let layout = Layout::new(size);

        let center = |index| {
            let tab = layout.tab(index).to_f64();
            tab.loc + tab.size.to_point().upscale(0.5)
        };

        assert_eq!(wall.tab_at(center(0), size), None);
        wall.toggle();
        for (index, tab) in Tab::ALL.into_iter().enumerate() {
            assert_eq!(wall.tab_at(center(index), size), Some(tab));
        }
        wall.step(-1);
        assert_eq!(wall.tab, Tab::System);
        wall.close();
        wall.toggle();
        assert_eq!(wall.tab, Tab::Home);
    }

    #[test]
    fn draws_wide_and_compact_pages_at_fractional_scale_without_overruns() {
        let fonts = Fonts {
            regular: None,
            bold: None,
        };
        for size in [(1280, 800), (320, 240), (3, 5)] {
            for tab in Tab::ALL {
                let frame = Frame::new(
                    FrameKey {
                        size: size.into(),
                        scale: 1.5,
                        tab,
                    },
                    &fonts,
                );
                assert!(frame.extent.w >= 1 && frame.extent.h >= 1);
            }
        }
    }
}
