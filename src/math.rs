//! RaTeX 0.1.15 math typesetting engine, cache, and tiny-skia rasterizer.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ratex_font::FontId;
use ratex_layout::{LayoutOptions, layout_with_fallback_metrics, to_display_list, validate_layout};
use ratex_types::color::Color as RatexColor;
use ratex_types::display_item::{DisplayItem, DisplayList};
use ratex_types::math_style::MathStyle;
use ratex_types::path_command::PathCommand;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::fonts::{FontSet, quantize_em};
use crate::theme::Rgba;

const MAX_FORMULA_CACHE: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FormulaKey {
    latex: Arc<str>,
    display: bool,
    size_tenths_px: u32,
    color_rgba: u32,
}

trait FormulaKeyRef {
    fn key_parts(&self) -> (&str, bool, u32, u32);
}

impl FormulaKeyRef for FormulaKey {
    fn key_parts(&self) -> (&str, bool, u32, u32) {
        (
            &self.latex,
            self.display,
            self.size_tenths_px,
            self.color_rgba,
        )
    }
}

struct FormulaLookup<'a> {
    latex: &'a str,
    display: bool,
    size_tenths_px: u32,
    color_rgba: u32,
}

impl FormulaKeyRef for FormulaLookup<'_> {
    fn key_parts(&self) -> (&str, bool, u32, u32) {
        (
            self.latex,
            self.display,
            self.size_tenths_px,
            self.color_rgba,
        )
    }
}

impl<'a> Borrow<dyn FormulaKeyRef + 'a> for FormulaKey {
    fn borrow(&self) -> &(dyn FormulaKeyRef + 'a) {
        self
    }
}

impl Hash for dyn FormulaKeyRef + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key_parts().hash(state);
    }
}

impl PartialEq for dyn FormulaKeyRef + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.key_parts() == other.key_parts()
    }
}

impl Eq for dyn FormulaKeyRef + '_ {}

impl Hash for FormulaKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key_parts().hash(state);
    }
}

struct LruNode {
    key: FormulaKey,
    formula: Arc<CachedFormula>,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Direct GPU/atlas primitive emitted from a RaTeX `DisplayList`, avoiding per-formula CPU rasterization.
#[derive(Debug, Clone)]
pub enum MathQuadItem {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: Rgba,
    },
    Glyph {
        x: f32,
        y: f32,
        em_tenths_px: u32,
        font_id: Option<FontId>,
        char_code: u32,
        color: Rgba,
    },
}

#[derive(Debug)]
pub struct CachedFormula {
    pub width_px: f32,
    /// Height above baseline in pixels (matches `display.height * font_size_px`).
    pub height_px: f32,
    /// Depth below baseline in pixels (matches `display.depth * font_size_px`).
    pub depth_px: f32,
    /// Extra padding around the rendered path pixmap (when present) so strokes never clip.
    pub pad_px: f32,
    /// Direct GPU rect/line and shared-atlas glyph items in formula-local pixel coordinates.
    pub items: Vec<MathQuadItem>,
    /// Optional fallback pixmap containing only `DisplayItem::Path` strokes/fills (if any).
    pub pixmap: Option<Pixmap>,
    pub error: Option<String>,
}

pub struct MathEngine {
    cache: HashMap<FormulaKey, usize>,
    nodes: Vec<Option<LruNode>>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
    max_entries: usize,
}

impl MathEngine {
    pub fn new() -> Self {
        Self::with_capacity(MAX_FORMULA_CACHE)
    }

    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            cache: HashMap::new(),
            nodes: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
            max_entries: max_entries.max(1),
        }
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.cache.clear();
        self.nodes.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
    }

    fn detach(&mut self, idx: usize) {
        let (prev, next) = {
            let node = self.nodes[idx].as_mut().expect("lru node must exist");
            (node.prev.take(), node.next.take())
        };
        match prev {
            Some(p) => {
                if let Some(p_node) = self.nodes[p].as_mut() {
                    p_node.next = next;
                }
            }
            None => self.head = next,
        }
        match next {
            Some(n) => {
                if let Some(n_node) = self.nodes[n].as_mut() {
                    n_node.prev = prev;
                }
            }
            None => self.tail = prev,
        }
    }

    fn push_front(&mut self, idx: usize) {
        let old_head = self.head;
        {
            let node = self.nodes[idx].as_mut().expect("lru node must exist");
            node.prev = None;
            node.next = old_head;
        }
        match old_head {
            Some(h) => {
                if let Some(h_node) = self.nodes[h].as_mut() {
                    h_node.prev = Some(idx);
                }
            }
            None => self.tail = Some(idx),
        }
        self.head = Some(idx);
    }

    fn touch(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        self.detach(idx);
        self.push_front(idx);
    }

    fn evict_lru(&mut self) {
        let Some(idx) = self.tail else {
            return;
        };
        self.detach(idx);
        if let Some(node) = self.nodes[idx].take() {
            self.cache.remove(&node.key);
            self.free.push(idx);
        }
    }

    pub fn get_or_layout(
        &mut self,
        latex: &str,
        display: bool,
        font_size_px: f32,
        color: Rgba,
        fonts: &FontSet,
    ) -> Arc<CachedFormula> {
        let size_tenths_px = (font_size_px * 10.0).round().max(10.0) as u32;
        let color_rgba = u32::from_be_bytes([color.r, color.g, color.b, color.a]);
        let lookup = FormulaLookup {
            latex,
            display,
            size_tenths_px,
            color_rgba,
        };
        if let Some(&idx) = self.cache.get(&lookup as &dyn FormulaKeyRef) {
            self.touch(idx);
            return Arc::clone(
                &self.nodes[idx]
                    .as_ref()
                    .expect("lru node must exist")
                    .formula,
            );
        }

        let actual_px = size_tenths_px as f32 / 10.0;
        let result = Arc::new(typeset_and_render(latex, display, actual_px, color, fonts));
        if self.cache.len() >= self.max_entries {
            self.evict_lru();
        }
        let key = FormulaKey {
            latex: Arc::from(latex),
            display,
            size_tenths_px,
            color_rgba,
        };
        let node = LruNode {
            key: key.clone(),
            formula: Arc::clone(&result),
            prev: None,
            next: None,
        };
        let idx = if let Some(slot) = self.free.pop() {
            self.nodes[slot] = Some(node);
            slot
        } else {
            let slot = self.nodes.len();
            self.nodes.push(Some(node));
            slot
        };
        self.cache.insert(key, idx);
        self.push_front(idx);
        result
    }
}

fn typeset_and_render(
    latex: &str,
    display: bool,
    font_size_px: f32,
    color: Rgba,
    fonts: &FontSet,
) -> CachedFormula {
    let ast = match ratex_parser::parse(latex) {
        Ok(nodes) => nodes,
        Err(err) => {
            return CachedFormula {
                width_px: 0.0,
                height_px: font_size_px * 0.8,
                depth_px: font_size_px * 0.2,
                pad_px: 0.0,
                items: Vec::new(),
                pixmap: None,
                error: Some(format!("TeX parse error: {}", err.message)),
            };
        }
    };

    let style = if display {
        MathStyle::Display
    } else {
        MathStyle::Text
    };
    let ratex_color = RatexColor::new(
        color.r as f32 / 255.0,
        color.g as f32 / 255.0,
        color.b as f32 / 255.0,
        color.a as f32 / 255.0,
    );
    let options = LayoutOptions::default()
        .with_style(style)
        .with_color(ratex_color);
    let fallback_metrics = fonts.fallback_metrics_for_text(latex);
    let layout_box = layout_with_fallback_metrics(&ast, &options, fallback_metrics);

    if let Err(err) = validate_layout(&layout_box) {
        return CachedFormula {
            width_px: 0.0,
            height_px: font_size_px * 0.8,
            depth_px: font_size_px * 0.2,
            pad_px: 0.0,
            items: Vec::new(),
            pixmap: None,
            error: Some(format!("TeX layout error: {err}")),
        };
    }

    let dl = to_display_list(&layout_box);
    let width_px = (dl.width as f32 * font_size_px).max(0.0);
    let height_px = (dl.height as f32 * font_size_px).max(0.0);
    let depth_px = (dl.depth as f32 * font_size_px).max(0.0);
    let pad_px = (font_size_px * 0.18).ceil().max(3.0);

    let (items, has_paths) = extract_direct_items(&dl, font_size_px);
    let pixmap = if has_paths {
        render_path_items(&dl, font_size_px, pad_px)
    } else {
        None
    };

    CachedFormula {
        width_px,
        height_px,
        depth_px,
        pad_px,
        items,
        pixmap,
        error: None,
    }
}

fn extract_direct_items(dl: &DisplayList, font_size_px: f32) -> (Vec<MathQuadItem>, bool) {
    let mut items = Vec::with_capacity(dl.items.len());
    let mut has_paths = false;

    for item in &dl.items {
        match item {
            DisplayItem::Rect {
                x,
                y,
                width,
                height,
                color,
            } => {
                items.push(MathQuadItem::Rect {
                    x: *x as f32 * font_size_px,
                    y: *y as f32 * font_size_px,
                    w: (*width as f32 * font_size_px).max(0.5),
                    h: (*height as f32 * font_size_px).max(0.5),
                    color: Rgba::from_ratex(*color),
                });
            }

            DisplayItem::Line {
                x,
                y,
                width,
                thickness,
                color,
                dashed,
            } => {
                let lx = *x as f32 * font_size_px;
                let cy = *y as f32 * font_size_px;
                let lw = (*width as f32 * font_size_px).max(0.0);
                let th = (*thickness as f32 * font_size_px).max(0.85);
                let top = cy - th * 0.5;
                let rgba = Rgba::from_ratex(*color);

                if *dashed {
                    let dash = (*thickness as f32 * font_size_px * 4.0).max(1.0);
                    let mut cur = 0.0;
                    while cur < lw {
                        let seg_w = dash.min(lw - cur);
                        items.push(MathQuadItem::Rect {
                            x: lx + cur,
                            y: top,
                            w: seg_w,
                            h: th,
                            color: rgba,
                        });
                        cur += dash * 2.0;
                    }
                } else if lw > 0.0 {
                    items.push(MathQuadItem::Rect {
                        x: lx,
                        y: top,
                        w: lw,
                        h: th,
                        color: rgba,
                    });
                }
            }

            DisplayItem::GlyphPath {
                x,
                y,
                scale,
                font: font_name,
                char_code,
                color,
            } => {
                let em_px = (font_size_px * *scale as f32).max(1.0);
                let (em_tenths_px, _) = quantize_em(em_px);
                items.push(MathQuadItem::Glyph {
                    x: *x as f32 * font_size_px,
                    y: *y as f32 * font_size_px,
                    em_tenths_px,
                    font_id: FontId::parse(font_name),
                    char_code: *char_code,
                    color: Rgba::from_ratex(*color),
                });
            }

            DisplayItem::Path { .. } => {
                has_paths = true;
            }
        }
    }

    (items, has_paths)
}

fn render_path_items(dl: &DisplayList, font_size_px: f32, pad_px: f32) -> Option<Pixmap> {
    let w = (dl.width as f32 * font_size_px + pad_px * 2.0).ceil() as u32;
    let h = ((dl.height + dl.depth) as f32 * font_size_px + pad_px * 2.0).ceil() as u32;
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return None;
    }

    let mut pixmap = Pixmap::new(w, h)?;
    let ox = pad_px;
    let oy = pad_px;

    for item in &dl.items {
        if let DisplayItem::Path {
            x,
            y,
            commands,
            fill,
            color,
        } = item
        {
            let px = ox + *x as f32 * font_size_px;
            let py = oy + *y as f32 * font_size_px;
            let mut pb = PathBuilder::new();
            for cmd in commands {
                match *cmd {
                    PathCommand::MoveTo { x: cx, y: cy } => {
                        pb.move_to(
                            px + cx as f32 * font_size_px,
                            py + cy as f32 * font_size_px,
                        );
                    }
                    PathCommand::LineTo { x: cx, y: cy } => {
                        pb.line_to(
                            px + cx as f32 * font_size_px,
                            py + cy as f32 * font_size_px,
                        );
                    }
                    PathCommand::QuadTo {
                        x1,
                        y1,
                        x: cx,
                        y: cy,
                    } => {
                        pb.quad_to(
                            px + x1 as f32 * font_size_px,
                            py + y1 as f32 * font_size_px,
                            px + cx as f32 * font_size_px,
                            py + cy as f32 * font_size_px,
                        );
                    }
                    PathCommand::CubicTo {
                        x1,
                        y1,
                        x2,
                        y2,
                        x: cx,
                        y: cy,
                    } => {
                        pb.cubic_to(
                            px + x1 as f32 * font_size_px,
                            py + y1 as f32 * font_size_px,
                            px + x2 as f32 * font_size_px,
                            py + y2 as f32 * font_size_px,
                            px + cx as f32 * font_size_px,
                            py + cy as f32 * font_size_px,
                        );
                    }
                    PathCommand::Close => {
                        pb.close();
                    }
                }
            }
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(Rgba::from_ratex(*color).to_skia());
                paint.anti_alias = true;
                if *fill {
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                } else {
                    let stroke = Stroke {
                        width: (font_size_px * 0.04).max(0.85),
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    };
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
        }
    }

    Some(pixmap)
}

#[test]
fn fraction_metrics_cache_and_ink() {
    let mut engine = MathEngine::new();
    let fonts = FontSet::load();
    let mut render = |display| {
        engine.get_or_layout(
            r"\frac{1}{x^2}",
            display,
            22.,
            Rgba::rgb(20, 20, 20),
            &fonts,
        )
    };
    let inline = render(false);
    assert!(Arc::ptr_eq(&inline, &render(false)));
    let block = render(true);
    assert!(!Arc::ptr_eq(&inline, &block));
    assert!(block.height_px > 0. && block.depth_px > 0.);
    assert!(
        block.items.iter().any(|i| matches!(i, MathQuadItem::Glyph { .. }))
            && block.items.iter().any(|i| matches!(i, MathQuadItem::Rect { .. }))
    );
}

#[test]
fn lru_evicts_least_recently_used_entry() {
    let mut engine = MathEngine::with_capacity(2);
    let fonts = FontSet::load();
    let color = Rgba::rgb(20, 20, 20);
    let other_color = Rgba::rgb(200, 30, 30);

    let a1 = engine.get_or_layout("a", false, 18.0, color, &fonts);
    let b1 = engine.get_or_layout("b", false, 18.0, color, &fonts);
    // Touch "a" so "b" becomes the least recently used entry.
    let a_hit = engine.get_or_layout("a", false, 18.0, color, &fonts);
    assert!(Arc::ptr_eq(&a1, &a_hit));

    // Inserting "c" must evict "b", keeping "a" cached.
    let _c1 = engine.get_or_layout("c", false, 18.0, color, &fonts);
    assert_eq!(engine.cache.len(), 2);
    let a_after = engine.get_or_layout("a", false, 18.0, color, &fonts);
    assert!(Arc::ptr_eq(&a1, &a_after));

    // Re-inserting "b" must miss and allocate a new CachedFormula (evicting "c").
    let b2 = engine.get_or_layout("b", false, 18.0, color, &fonts);
    assert!(!Arc::ptr_eq(&b1, &b2));
    assert_eq!(engine.cache.len(), 2);

    // Different color/size must produce distinct entries and respect capacity.
    let b_color = engine.get_or_layout("b", false, 18.0, other_color, &fonts);
    assert!(!Arc::ptr_eq(&b2, &b_color));
    assert_eq!(engine.cache.len(), 2);
    let b_size = engine.get_or_layout("b", false, 24.0, other_color, &fonts);
    assert!(!Arc::ptr_eq(&b_color, &b_size));
    assert_eq!(engine.cache.len(), 2);
    let b_color_hit = engine.get_or_layout("b", false, 18.0, other_color, &fonts);
    assert!(Arc::ptr_eq(&b_color, &b_color_hit));
}

#[test]
fn lru_respects_min_capacity_and_clear() {
    let mut engine = MathEngine::with_capacity(0);
    let fonts = FontSet::load();
    let color = Rgba::rgb(20, 20, 20);

    let x1 = engine.get_or_layout("x", false, 18.0, color, &fonts);
    assert!(Arc::ptr_eq(
        &x1,
        &engine.get_or_layout("x", false, 18.0, color, &fonts)
    ));
    let y1 = engine.get_or_layout("y", false, 18.0, color, &fonts);
    assert_eq!(engine.cache.len(), 1);
    let x2 = engine.get_or_layout("x", false, 18.0, color, &fonts);
    assert!(!Arc::ptr_eq(&x1, &x2));
    assert!(!Arc::ptr_eq(&y1, &x2));
    engine.clear();
    assert!(engine.cache.is_empty());
    assert!(engine.head.is_none() && engine.tail.is_none());
}
