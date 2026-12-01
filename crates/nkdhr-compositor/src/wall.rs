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
    detail: Option<Detail>,
    pan: [Point<f64, Logical>; 5],
    fonts: OnceCell<Fonts>,
    frame: RefCell<Option<Frame>>,
}

#[derive(Clone, Copy)]
struct Detail {
    index: usize,
    return_pan: Point<f64, Logical>,
}

impl Wall {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.tab = Tab::Home;
            self.pan[Tab::Home as usize] = Point::default();
            self.detail = None;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn select(&mut self, tab: Tab) {
        if self.open {
            self.tab = tab;
            self.detail = None;
        }
    }

    pub fn step(&mut self, direction: i32) {
        let current = self.tab as i32;
        let count = Tab::ALL.len() as i32;
        let next = (current + direction.rem_euclid(count)).rem_euclid(count);
        self.select(Tab::ALL[next as usize]);
    }

    pub fn click(&mut self, point: Point<f64, Logical>, size: Size<i32, Logical>) {
        if !self.open {
            return;
        }
        let layout = self.layout(size);
        if let Some(tab) = layout.tab_at(point) {
            self.select(tab);
        } else if self.detail.is_some() && layout.back().to_f64().contains(point) {
            self.back();
        } else if let Some(index) = layout.tile_at(point) {
            self.detail = Some(Detail {
                index,
                return_pan: self
                    .detail
                    .map_or(self.pan[self.tab as usize], |detail| detail.return_pan),
            });
        }
    }

    pub fn pan(&mut self, delta: Point<f64, Logical>, size: Size<i32, Logical>) {
        let position = &mut self.pan[self.tab as usize];
        *position = Layout::clamp_pan(size, *position + delta);
    }

    pub fn back(&mut self) -> bool {
        let Some(detail) = self.detail.take() else {
            return false;
        };
        self.pan[self.tab as usize] = detail.return_pan;
        true
    }

    fn layout(&self, size: Size<i32, Logical>) -> Layout {
        Layout::new(size, self.detail.is_some(), self.pan[self.tab as usize])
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
            detail: self.detail.map(|detail| detail.index),
            pan: self.pan[self.tab as usize].to_i32_round(),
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
    detail: Option<usize>,
    pan: Point<i32, Logical>,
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
                clip: rect(0, 0, key.size.w, key.size.h),
            };
            let layout = Layout::new(key.size, key.detail.is_some(), key.pan.to_f64());
            paint.wall(layout, key.tab, key.detail);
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

const LEAF_GRID: i32 = 12;
const LEAF_ROWS: i32 = 14;
const SLOTS_PER_LEAF: usize = 12;
type Slot = (i32, i32, i32, i32);

const LEFT_SLOTS: [Slot; SLOTS_PER_LEAF] = [
    (0, 0, 7, 3),
    (7, 0, 5, 2),
    (7, 2, 5, 3),
    (0, 3, 3, 2),
    (3, 3, 4, 2),
    (0, 5, 5, 3),
    (5, 5, 7, 2),
    (5, 7, 7, 1),
    (0, 8, 8, 3),
    (8, 8, 4, 3),
    (0, 11, 4, 3),
    (4, 11, 8, 3),
];

const RIGHT_SLOTS: [Slot; SLOTS_PER_LEAF] = [
    (0, 0, 4, 2),
    (4, 0, 8, 2),
    (0, 2, 4, 3),
    (4, 2, 3, 2),
    (7, 2, 5, 4),
    (4, 4, 3, 2),
    (0, 5, 4, 3),
    (4, 6, 8, 2),
    (0, 8, 7, 3),
    (7, 8, 5, 3),
    (0, 11, 5, 3),
    (5, 11, 7, 3),
];

struct Layout {
    size: Size<i32, Logical>,
    leaves: [Rect; 2],
    seam: Rect,
    tabs: Rect,
    pan: Point<i32, Logical>,
}

impl Layout {
    fn new(size: Size<i32, Logical>, detail: bool, pan: Point<f64, Logical>) -> Self {
        let tab_width = (size.w * 3 / 5).clamp(270, 600).min(size.w);
        let tab_height = (size.h / 14).clamp(32, 54).min(size.h);
        let inset = (size.h / 32).clamp(10, 22).min(size.h - tab_height);
        let tabs = rect(
            (size.w - tab_width) / 2,
            size.h - tab_height - inset,
            tab_width,
            tab_height,
        );
        let seam_width = if detail {
            (size.w * 31 / 100).clamp(128, 360)
        } else {
            (size.w / 14).clamp(42, 100)
        }
        .min(size.w * 3 / 5);
        let seam = rect((size.w - seam_width) / 2, 0, seam_width, size.h);
        let left = rect(0, 0, seam.loc.x - 2, size.h);
        let right_x = (seam.loc.x + seam.size.w + 2).min(size.w);
        let right = rect(right_x, 0, size.w - right_x, size.h);
        Self {
            size,
            leaves: [left, right],
            seam,
            tabs,
            pan: Self::clamp_pan(size, pan).to_i32_round(),
        }
    }

    fn clamp_pan(size: Size<i32, Logical>, pan: Point<f64, Logical>) -> Point<f64, Logical> {
        let horizontal = f64::from(size.w / 19);
        let vertical = f64::from((Self::row_height(size) * LEAF_ROWS - size.h).max(0));
        (
            pan.x.clamp(-horizontal, horizontal),
            pan.y.clamp(-vertical, 0.0),
        )
            .into()
    }

    fn row_height(size: Size<i32, Logical>) -> i32 {
        (size.h / 7).max(1)
    }

    fn tiles(&self, leaf: usize) -> impl Iterator<Item = (usize, Rect)> {
        let area = self.leaves[leaf];
        let slots = [LEFT_SLOTS, RIGHT_SLOTS][leaf];
        let extra = self.size.w / 19;
        let width = area.size.w + extra * 2;
        let start_x = area.loc.x - extra + self.pan.x;
        let row = Self::row_height(self.size);
        let start_y = self.pan.y - row / 10;
        let gap = (self.size.w / 225).clamp(2, 6);
        slots
            .into_iter()
            .enumerate()
            .map(move |(index, (x, y, w, h))| {
                let left = start_x + x * width / LEAF_GRID;
                let right = start_x + (x + w) * width / LEAF_GRID;
                let tile = rect(left, start_y + y * row, right - left - gap, h * row - gap);
                (leaf * SLOTS_PER_LEAF + index, tile)
            })
    }

    fn tile_at(&self, point: Point<f64, Logical>) -> Option<usize> {
        self.leaves
            .iter()
            .position(|area| area.to_f64().contains(point))
            .and_then(|leaf| {
                self.tiles(leaf)
                    .find(|(_, tile)| tile.to_f64().contains(point))
            })
            .map(|(index, _)| index)
    }

    fn back(&self) -> Rect {
        rect(
            self.seam.loc.x + 15,
            17,
            (self.seam.size.w - 30).clamp(0, 88),
            35,
        )
    }

    fn tab_at(&self, point: Point<f64, Logical>) -> Option<Tab> {
        Tab::ALL
            .into_iter()
            .enumerate()
            .find_map(|(index, tab)| self.tab(index).to_f64().contains(point).then_some(tab))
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
const MUTED: Color = [199, 205, 215, 255];
const ACCENT: Color = [196, 201, 232, 255];
const SHADE: Color = [12, 13, 21, 215];
const PANEL: Color = [17, 19, 26, 255];
const RULE: Color = [123, 130, 159, 57];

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
    clip: Rect,
}

#[derive(Clone, Copy)]
struct Tile {
    title: &'static str,
    label: &'static str,
    kind: Tab,
    palette: usize,
}

impl Tile {
    fn get(tab: Tab, index: usize) -> Self {
        let (title, label, kind) = match tab {
            Tab::Home => HOME_TILES[index],
            Tab::Applications => (APPLICATION_TITLES[index], "Application", Tab::Applications),
            Tab::Files => (FILE_TITLES[index], "Place", Tab::Files),
            Tab::Workspaces => (WORKSPACE_TITLES[index], "Workspace", Tab::Workspaces),
            Tab::System => (SYSTEM_TITLES[index], "System", Tab::System),
        };
        let order = [
            0, 1, 2, 5, 3, 6, 4, 3, 2, 5, 1, 0, 3, 4, 5, 2, 1, 0, 3, 6, 4, 0, 2, 5,
        ];
        Self {
            title,
            label,
            kind,
            palette: (order[index] + tab as usize * 2) % COVERS.len(),
        }
    }

    fn description(self) -> &'static str {
        match self.kind {
            Tab::Home => "Items you want to keep close at hand.",
            Tab::Applications => "An application entry in the desktop catalogue.",
            Tab::Files => "A place to collect or browse your files.",
            Tab::Workspaces => "A view of your windows on the desktop.",
            Tab::System => "A setting for this desktop session.",
        }
    }
}

const HOME_TILES: [(&str, &str, Tab); 24] = [
    ("Projects", "Folder", Tab::Files),
    ("Terminal", "Application", Tab::Applications),
    ("Documents", "Folder", Tab::Files),
    ("Downloads", "Folder", Tab::Files),
    ("Desk", "Workspace", Tab::Workspaces),
    ("Settings", "System", Tab::System),
    ("Recent files", "Collection", Tab::Home),
    ("Music", "Folder", Tab::Files),
    ("Pictures", "Folder", Tab::Files),
    ("Browser", "Application", Tab::Applications),
    ("Displays", "System", Tab::System),
    ("Archive", "Folder", Tab::Files),
    ("Workspace 02", "Workspace", Tab::Workspaces),
    ("Applications", "Collection", Tab::Applications),
    ("Screenshots", "Folder", Tab::Files),
    ("Network", "System", Tab::System),
    ("Pinned", "Collection", Tab::Home),
    ("Audio", "System", Tab::System),
    ("File manager", "Application", Tab::Applications),
    ("Workspace 03", "Workspace", Tab::Workspaces),
    ("Editing", "Collection", Tab::Home),
    ("Notes", "Folder", Tab::Files),
    ("Power", "System", Tab::System),
    ("Fonts", "System", Tab::System),
];

const APPLICATION_TITLES: [&str; 24] = [
    "Terminal",
    "Accessories",
    "Text editor",
    "Documents",
    "Network tools",
    "Developer tools",
    "Package manager",
    "Utilities",
    "Photo viewer",
    "Fonts",
    "System monitor",
    "Archive manager",
    "File manager",
    "Browser",
    "Media player",
    "Graphics",
    "Office",
    "Settings",
    "Calendar",
    "Calculator",
    "Maps",
    "Video",
    "Passwords",
    "Accessibility",
];

const FILE_TITLES: [&str; 24] = [
    "Home directory",
    "Documents",
    "Projects",
    "Desktop",
    "Downloads",
    "Archive",
    "Screenshots",
    "Templates",
    "Backups",
    "Shared files",
    "Notes",
    "Disk",
    "Pictures",
    "Music",
    "Videos",
    "Fonts",
    "Recent files",
    "Bookmarks",
    "Source",
    "Writing",
    "Scans",
    "Exports",
    "Attachments",
    "Drives",
];

const WORKSPACE_TITLES: [&str; 24] = [
    "Current desktop",
    "Workspace 02",
    "Workspace 03",
    "Workspace 04",
    "Workspace 05",
    "Workspace 06",
    "Workspace 07",
    "Workspace 08",
    "Workspace 09",
    "Workspace 10",
    "Desktop overview",
    "Window groups",
    "Window stack",
    "Window focus",
    "Recent windows",
    "Pinned windows",
    "Window placement",
    "Window layouts",
    "Application windows",
    "Window geometry",
    "Window navigation",
    "Window size",
    "Window borders",
    "Active window",
];

const SYSTEM_TITLES: [&str; 24] = [
    "Displays",
    "Keyboard",
    "Appearance",
    "System status",
    "Bluetooth",
    "Input",
    "Applications",
    "Privacy",
    "Sound",
    "Network",
    "Updates",
    "About",
    "Session",
    "Power",
    "Mouse",
    "Accessibility",
    "Desktop",
    "Language",
    "Time and date",
    "Notifications",
    "Storage",
    "Shortcuts",
    "Users",
    "Default apps",
];

const COVERS: [([u8; 3], [u8; 3], Color); 7] = [
    ([96, 126, 104], [20, 29, 28], [208, 220, 162, 105]),
    ([85, 125, 159], [22, 29, 53], [159, 207, 218, 107]),
    ([146, 83, 106], [40, 21, 39], [231, 161, 135, 98]),
    ([100, 86, 150], [26, 23, 49], [205, 187, 242, 108]),
    ([137, 105, 66], [43, 28, 26], [239, 192, 116, 111]),
    ([56, 125, 132], [18, 39, 46], [139, 222, 210, 103]),
    ([142, 85, 66], [42, 24, 30], [213, 147, 98, 108]),
];

impl Paint<'_> {
    fn wall(&mut self, layout: Layout, tab: Tab, detail: Option<usize>) {
        let mut background = [0; 4];
        over(&mut background, SHADE);
        self.pixels.as_chunks_mut::<4>().0.fill(background);
        let screen = self.clip;
        for (leaf, area) in layout.leaves.into_iter().enumerate() {
            self.clip = area;
            for (index, tile) in layout.tiles(leaf) {
                if tile.overlaps(area) {
                    self.tile(tile, Tile::get(tab, index), index, detail == Some(index));
                }
            }
        }
        self.clip = screen;
        self.seam(&layout, tab, detail);

        self.rounded(layout.tabs, 18, [13, 15, 21, 248]);
        for (index, item) in Tab::ALL.into_iter().enumerate() {
            let button = layout.tab(index);
            let active = item == tab;
            if active {
                self.rounded(inset(button, 4), 14, [49, 53, 66, 255]);
                let line_y = button.loc.y + button.size.h - (button.size.h / 6).max(3);
                let line_w = (button.size.w / 5).max(1);
                self.rounded(
                    rect(
                        button.loc.x + (button.size.w - line_w) / 2,
                        line_y,
                        line_w,
                        2,
                    ),
                    1,
                    ACCENT,
                );
            }
            self.text(
                inset(button, 6),
                item.title(),
                13.0,
                if active { INK } else { MUTED },
                Align::Center,
            );
        }
    }

    fn tile(&mut self, area: Rect, tile: Tile, index: usize, selected: bool) {
        let clip = self.clip;
        let Some(visible) = area.intersection(clip) else {
            return;
        };
        self.clip = visible;
        self.cover(area, tile, index);
        let pad = (area.size.w / 16).clamp(7, 20);
        let inner = inset(
            rect(visible.loc.x, area.loc.y, visible.size.w, area.size.h),
            pad,
        );
        if inner.size.w >= 40 && inner.size.h >= 32 {
            let glyph_size = (inner.size.w / 11).clamp(11, 16);
            self.icon(
                rect(inner.loc.x, inner.loc.y, glyph_size, glyph_size),
                tile.kind,
            );
            let label_y = inner.loc.y + inner.size.h - 14;
            let title_y = label_y - 29;
            self.title(
                rect(inner.loc.x, title_y, inner.size.w, 30),
                tile.title,
                22.0,
            );
            self.text(
                rect(inner.loc.x, label_y, inner.size.w, 15),
                tile.label,
                11.0,
                MUTED,
                Align::Start,
            );
        }
        if selected {
            self.outline(area, 2, ACCENT);
        }
        self.clip = clip;
    }

    fn cover(&mut self, area: Rect, tile: Tile, index: usize) {
        let (light, shade, ink) = COVERS[tile.palette];
        let (left, top, right, bottom) = self.bounds(area);
        let origin = (f64::from(area.loc.y) * self.scale).round() as i32;
        let extent = (f64::from(area.size.h) * self.scale).round().max(1.0) as i32;
        for y in top..bottom {
            let t = ((y - origin) * 255 / extent).clamp(0, 255);
            let mix = |i: usize| {
                ((i32::from(light[i]) * (255 - t) + i32::from(shade[i]) * t) / 255) as u8
            };
            self.row(left, right, y, [mix(0), mix(1), mix(2), 255]);
        }
        let w = area.size.w;
        let h = area.size.h;
        let x = area.loc.x;
        let y = area.loc.y;
        let muted = [ink[0], ink[1], ink[2], ink[3] / 2];
        let ink = [ink[0], ink[1], ink[2], (u16::from(ink[3]) * 3 / 4) as u8];
        match (index + tile.kind as usize) % 5 {
            0 => {
                let side = w.min(h * 6 / 5);
                self.rounded(rect(x + w / 3, y + h / 9, side, side), side / 2, muted);
                self.rounded(
                    rect(x + w / 2, y + h / 5, side / 2, side / 2),
                    side / 4,
                    ink,
                );
                self.fill(rect(x + w / 7, y + h / 2, w * 6 / 7, h / 11), muted);
            }
            1 => {
                self.fill(rect(x + w / 8, y + h / 6, w * 3 / 4, h / 2), muted);
                self.fill(rect(x + w / 4, y + h / 9, w * 3 / 4, h / 3), ink);
                self.fill(rect(x + w / 2, y + h * 4 / 9, w / 2, h / 12), ink);
            }
            2 => {
                self.fill(rect(x, y + h / 6, w, h / 7), muted);
                self.fill(rect(x + w / 5, y + h / 3, w, h / 7), ink);
                self.fill(rect(x + w / 2, y + h / 2, w / 2, h / 8), muted);
            }
            3 => {
                let side = w.min(h) / 2;
                self.rounded(rect(x + w / 5, y + h / 8, side, side), side / 2, ink);
                self.rounded(rect(x + w / 2, y + h / 4, side, side), side / 2, muted);
            }
            _ => {
                for i in 0..4 {
                    self.fill(
                        rect(x + w / 5 + i * w / 9, y + h / 7 + i * h / 11, w, h / 16),
                        if i % 2 == 0 { ink } else { muted },
                    );
                }
            }
        }
        self.fill(rect(x, y + h * 2 / 3, w, h / 3), [10, 12, 20, 57]);
    }

    fn seam(&mut self, layout: &Layout, tab: Tab, detail: Option<usize>) {
        let area = layout.seam;
        self.fill(area, PANEL);
        self.fill(rect(area.loc.x, 0, 1, area.size.h), RULE);
        self.fill(rect(area.loc.x + area.size.w - 1, 0, 1, area.size.h), RULE);
        if let Some(index) = detail {
            let tile = Tile::get(tab, index);
            let back = layout.back();
            let content = inset(area, (area.size.w / 12).clamp(10, 28));
            let art_y = content.loc.y + 67;
            let art_h = (area.size.h / 4).clamp(0, 204);
            self.rounded(back, 9, [43, 46, 60, 255]);
            self.text(back, "Back", 13.0, INK, Align::Center);
            let cover = rect(content.loc.x, art_y, content.size.w, art_h);
            let clip = self.clip;
            if let Some(visible) = clip.intersection(cover) {
                self.clip = visible;
                self.cover(cover, tile, index);
            }
            self.clip = clip;
            self.title(
                rect(content.loc.x, art_y + art_h + 18, content.size.w, 42),
                tile.title,
                31.0,
            );
            self.text(
                rect(content.loc.x, art_y + art_h + 62, content.size.w, 20),
                tile.label,
                13.0,
                ACCENT,
                Align::Start,
            );
            self.fill(
                rect(content.loc.x, art_y + art_h + 101, content.size.w, 1),
                RULE,
            );
            self.text(
                rect(content.loc.x, art_y + art_h + 112, content.size.w, 29),
                tile.description(),
                15.0,
                MUTED,
                Align::Start,
            );
            return;
        }

        let inner = inset(area, (area.size.w / 8).clamp(5, 12));
        let glyph = (inner.size.w / 3).clamp(9, 23);
        let x = inner.loc.x + (inner.size.w - glyph) / 2;
        self.icon(rect(x, 24, glyph, glyph), tab);
        self.text(
            rect(inner.loc.x, 55, inner.size.w, 22),
            tab.title(),
            15.0,
            INK,
            Align::Center,
        );
        let rule = (inner.size.w / 3).max(1);
        self.fill(
            rect(inner.loc.x + (inner.size.w - rule) / 2, 96, rule, 1),
            RULE,
        );
    }

    fn icon(&mut self, area: Rect, tab: Tab) {
        let width = area.size.w;
        let unit = width / 8;
        let stroke = (width / 19).max(1);
        let line = [217, 224, 233, 231];
        let block = [192, 201, 223, 191];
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
        let (left, top, right, bottom) = self.unclipped_bounds(area);
        let (clip_left, clip_top, clip_right, clip_bottom) = self.bounds(area);
        if clip_left == clip_right || clip_top == clip_bottom {
            return;
        }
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
                    if gx >= clip_left && gx < clip_right && gy >= clip_top && gy < clip_bottom {
                        self.blend(gx, gy, [color[0], color[1], color[2], alpha]);
                    }
                }
                cursor += metrics.advance_width;
            }
        } else {
            self.bitmap_text(
                (left, top, right, bottom),
                (clip_left, clip_top, clip_right, clip_bottom),
                text,
                px,
                color,
                align,
            );
        }
    }

    fn bitmap_text(
        &mut self,
        bounds: (i32, i32, i32, i32),
        clip: (i32, i32, i32, i32),
        text: &str,
        px: f32,
        color: Color,
        align: Align,
    ) {
        let (left, top, right, bottom) = bounds;
        let (clip_left, clip_top, clip_right, clip_bottom) = clip;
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
                            let y = y + row as i32 * pixel + dy;
                            let left = (x + column * pixel).max(clip_left);
                            let right = (x + (column + 1) * pixel).min(clip_right);
                            if y >= clip_top && y < clip_bottom && left < right {
                                self.row(left, right, y, color);
                            }
                        }
                    }
                }
            }
        }
    }

    fn bounds(&self, area: Rect) -> (i32, i32, i32, i32) {
        let Some(area) = area.intersection(self.clip) else {
            return (0, 0, 0, 0);
        };
        let (left, top, right, bottom) = self.unclipped_bounds(area);
        (
            left.clamp(0, self.extent.w),
            top.clamp(0, self.extent.h),
            right.clamp(0, self.extent.w),
            bottom.clamp(0, self.extent.h),
        )
    }

    fn unclipped_bounds(&self, area: Rect) -> (i32, i32, i32, i32) {
        let scaled = |value| (f64::from(value) * self.scale).round() as i32;
        (
            scaled(area.loc.x),
            scaled(area.loc.y),
            scaled(area.loc.x + area.size.w),
            scaled(area.loc.y + area.size.h),
        )
    }

    fn fill(&mut self, area: Rect, color: Color) {
        let (left, top, right, bottom) = self.bounds(area);
        for row in top..bottom {
            self.row(left, right, row, color);
        }
    }

    fn rounded(&mut self, area: Rect, radius: i32, color: Color) {
        let (clip_left, clip_top, clip_right, clip_bottom) = self.bounds(area);
        let (left, top, right, bottom) = self.unclipped_bounds(area);
        let radius = (f64::from(radius) * self.scale)
            .round()
            .min(f64::from((right - left).min(bottom - top)) / 2.0);
        for row in clip_top..clip_bottom {
            let edge = (row - top).min(bottom - row - 1);
            let distance = (radius - f64::from(edge) - 0.5).max(0.0);
            let indent = (radius - (radius * radius - distance * distance).sqrt()).round() as i32;
            let start = (left + indent).max(clip_left);
            let end = (right - indent).min(clip_right);
            if start < end {
                self.row(start, end, row, color);
            }
        }
    }

    fn row(&mut self, left: i32, right: i32, y: i32, color: Color) {
        let row = y as usize * self.extent.w as usize;
        let bytes = &mut self.pixels[(row + left as usize) * 4..(row + right as usize) * 4];
        let pixels = bytes.as_chunks_mut::<4>().0;
        if color[3] == 255 {
            pixels.fill(color);
        } else {
            for pixel in pixels {
                over(pixel, color);
            }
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
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [30, 1, 1, 14, 1, 1, 30],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 16, 30, 1, 1, 30],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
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
        let layout = Layout::new(size, false, Point::default());

        let center = |index| {
            let tab = layout.tab(index).to_f64();
            tab.loc + tab.size.to_point().upscale(0.5)
        };

        wall.click(center(4), size);
        assert_eq!(wall.tab, Tab::Home);
        wall.toggle();
        for (index, tab) in Tab::ALL.into_iter().enumerate() {
            wall.click(center(index), size);
            assert_eq!(wall.tab, tab);
        }
        wall.step(1);
        assert_eq!(wall.tab, Tab::Home);
        wall.close();
        wall.toggle();
        assert_eq!(wall.tab, Tab::Home);
    }

    #[test]
    fn selecting_a_tile_opens_the_seam_and_back_keeps_the_wall_position() {
        let mut wall = Wall::default();
        let size = (1280, 800).into();
        wall.toggle();
        wall.pan((-20.0, -65.0).into(), size);
        let resting = wall.layout(size);
        let point = (260.0, 160.0).into();
        let index = resting.tile_at(point);
        assert!(index.is_some());
        wall.click(point, size);
        assert_eq!(wall.detail.map(|detail| detail.index), index);
        let expanded = wall.layout(size);
        assert!(expanded.seam.size.w > resting.seam.size.w * 2);
        assert!(expanded.leaves[0].size.w < resting.leaves[0].size.w);
        assert!(expanded.leaves[1].size.w < resting.leaves[1].size.w);
        wall.pan((-10.0, -95.0).into(), size);
        assert_ne!(wall.layout(size).pan, resting.pan);
        assert!(wall.back());
        assert_eq!(wall.layout(size).pan, resting.pan);
        assert!(!wall.back());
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
                        detail: None,
                        pan: Point::default(),
                    },
                    &fonts,
                );
                assert!(frame.extent.w >= 1 && frame.extent.h >= 1);
            }
        }
    }
}
