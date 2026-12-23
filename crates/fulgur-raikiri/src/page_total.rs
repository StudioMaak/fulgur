//! The number of pages in the document body.
//!
//! An element with `data-fulgur-value="pages"` shows the number of pages. The
//! number is only known after layout, so the element is laid out with a
//! stand-in, digits in its text or generated content, and the number is drawn
//! in place of those. Nothing moves to make room: the stand-in reserves it, or
//! the width of the element when that is an inline block with nothing else in
//! it. Other boxes can have something else in their free space, such as a
//! float.
//!
//! Every marked element shows the number or is reported. What is filled in is
//! what is known to come out right; anything else keeps its text.
//!
//! Raikiri resolves the `pages` counter (CSS Paged Media 3 §7.1) in page
//! margin boxes only. In the body `counter(pages)` is a counter of the
//! document, which is reported where it is drawn.

use crate::info;
use fulgur_core::info::{HeadingInfo, Warning, WarningKind};
use raikiri_dom::{Glyph, PositionedGlyphRun, RunSource};
use raikiri_html::{
    DocumentLayout, DomView, FragmentKind, GeneratedKind, HtmlDocument, NodeId, Page,
};
use raikiri_style::property::{ContentComponent, Direction, DisplayValue, TextAlign, Visibility};
use raikiri_style::{ComputedValues, PseudoElem};
use skrifa::MetadataProvider;
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

const ATTRIBUTE: &str = "data-fulgur-value";
const VALUE: &str = "pages";
const COUNTER: &str = "pages";

/// Room for two digits in a marked element that is empty. Any rule of the
/// document or the bundle for its `::after` wins.
pub(crate) const STAND_IN_STYLESHEET: &str =
    "@layer { :where([data-fulgur-value=\"pages\"]:empty)::after { content: \"00\" } }";

/// How far, in px, a number can stick out before it is reported. It allows
/// for rounding.
const TOLERANCE: f32 = 0.5;

/// What the cascade says about generated content, which is not known after
/// layout.
#[derive(Default)]
pub(crate) struct Generated {
    /// The pseudo-elements that show `counter(pages)`.
    counters: HashSet<(NodeId, GeneratedKind)>,
    /// How many pieces of generated content elements have.
    pieces: HashMap<NodeId, usize>,
}

impl Generated {
    pub(crate) fn of(document: &HtmlDocument) -> Self {
        let mut generated = Self::default();
        for ((node, pseudo), style) in &document.cascade().pseudo {
            let kind = match pseudo {
                PseudoElem::Before => GeneratedKind::Before,
                PseudoElem::After => GeneratedKind::After,
                PseudoElem::Marker => GeneratedKind::Marker,
                _ => continue,
            };
            let node = NodeId(node.0);
            if style.content.iter().any(shows_counter) {
                generated.counters.insert((node, kind));
            }
            *generated.pieces.entry(node).or_default() += style.content.iter().count();
        }
        generated
    }
}

fn shows_counter(item: &ContentComponent) -> bool {
    matches!(item,
        ContentComponent::Counter { name, .. } | ContentComponent::Counters { name, .. }
            if name == COUNTER)
}

/// A marked element.
#[derive(Default)]
struct Mark {
    /// The number of text nodes in it, without blank ones.
    texts: usize,
    /// The number of elements, texts and pieces of generated content in it.
    pieces: usize,
    /// Whether the document hides it.
    hidden: bool,
}

/// The number of pages of a document, and where it is shown.
#[derive(Default)]
pub(crate) struct PageTotal {
    /// The number between two spaces, which the text it replaces can have.
    padded: String,
    marks: HashMap<NodeId, Mark>,
    /// The marked elements and everything in them, by the marked element.
    marked: HashMap<NodeId, NodeId>,
    /// The elements around the marked ones.
    around: HashSet<NodeId>,
    generated: Generated,
    /// The values asked for that do not exist.
    unknown: BTreeSet<String>,
}

/// What drawing found out. Pages are given by their numbers.
#[derive(Default)]
pub(crate) struct Drawn {
    /// The marked elements that show the number.
    shown: HashSet<NodeId>,
    /// The pages with a marked element that keeps its text.
    kept: BTreeSet<u32>,
    /// The pages where the number does not fit in its place.
    tight: BTreeSet<u32>,
    /// The pages that show `counter(pages)`.
    counter: BTreeSet<u32>,
}

impl PageTotal {
    pub(crate) fn new(document: &DocumentLayout, generated: Generated) -> Self {
        let mut total = Self {
            padded: format!(" {} ", document.page_count()),
            generated,
            ..Self::default()
        };
        let Some(first) = document.page(0) else {
            return total;
        };
        let dom = first.dom();
        let mut pending = vec![(dom.root(), None)];
        while let Some((node, mut mark)) = pending.pop() {
            match (mark, dom.attr(node, ATTRIBUTE)) {
                (None, Some(VALUE)) => {
                    mark = Some(node);
                    let hidden = is_hidden(&first, dom, node);
                    total.marks.insert(
                        node,
                        Mark {
                            hidden,
                            ..Mark::default()
                        },
                    );
                    let parents = std::iter::successors(dom.parent(node), |&node| dom.parent(node));
                    for parent in parents {
                        if !total.around.insert(parent) {
                            break;
                        }
                    }
                }
                (None, Some(value)) => {
                    total.unknown.insert(value.to_owned());
                }
                _ => {}
            }
            if let Some(mark) = mark {
                total.marked.insert(node, mark);
                let counts = total.marks.entry(mark).or_default();
                let is_text = dom.text(node).is_some_and(|text| !text.trim().is_empty());
                counts.texts += usize::from(is_text);
                let is_inside = node != mark && dom.local_name(node).is_some();
                counts.pieces += usize::from(is_text || is_inside);
                counts.pieces += total.generated.pieces.get(&node).copied().unwrap_or(0);
            }
            pending.extend(dom.children(node).map(|child| (child, mark)));
        }
        total
    }

    fn digits(&self) -> &str {
        self.padded.trim()
    }

    /// The text of `page`, with the number in place of the digits of the
    /// marked elements. `source` maps a node of the page to the document's.
    pub(crate) fn text_runs<'a>(
        &'a self,
        page: &Page<'a>,
        source: impl Fn(NodeId) -> Option<NodeId>,
        number: u32,
        drawn: &mut Drawn,
    ) -> Vec<PositionedGlyphRun<'a>> {
        let mut runs = page.text_runs();
        if self.marks.is_empty() && self.generated.counters.is_empty() {
            return runs;
        }
        // The text of each marked element, `None` when it has more than one.
        let mut texts: HashMap<NodeId, Option<usize>> = HashMap::new();
        for (index, run) in runs.iter().enumerate() {
            let (node, kind) = match run.source {
                RunSource::Text(node) | RunSource::Ellipsis(node) => (source(node), None),
                RunSource::Generated(node, kind) => (source(node), Some(kind)),
                _ => continue,
            };
            let Some(node) = node else { continue };
            if let Some(&mark) = self.marked.get(&node) {
                if kind != Some(GeneratedKind::Marker) && !run.text.trim().is_empty() {
                    texts
                        .entry(mark)
                        .and_modify(|index| *index = None)
                        .or_insert(Some(index));
                }
            } else if kind.is_some_and(|kind| self.generated.counters.contains(&(node, kind))) {
                drawn.counter.insert(number);
            }
        }
        for (mark, index) in texts {
            let is_single = self.marks.get(&mark).is_some_and(|mark| mark.texts <= 1);
            let fits = index
                .filter(|_| is_single)
                .and_then(|index| self.fill(&mut runs[index], page, mark, &source));
            match fits {
                Some(fits) => {
                    drawn.shown.insert(mark);
                    if !fits {
                        drawn.tight.insert(number);
                    }
                }
                None => {
                    drawn.kept.insert(number);
                }
            }
        }
        runs
    }

    /// Draw the number in place of the digits of `run`, the text of the
    /// element `mark`. Whether it fits there; `None` when `run` is not changed
    /// because it is not known how.
    fn fill<'a>(
        &'a self,
        run: &mut PositionedGlyphRun<'a>,
        page: &Page<'a>,
        mark: NodeId,
        source: impl Fn(NodeId) -> Option<NodeId>,
    ) -> Option<bool> {
        let digits = digits(run.text)?;
        if run.color.a == 0 || run.font_size <= 0.0 {
            return None;
        }
        let node = match run.source {
            RunSource::Text(node) => page.dom().parent(node)?,
            RunSource::Generated(node, _) => node,
            _ => return None,
        };
        let spacing = page.computed(node)?.letter_spacing.px();
        let replaced = |glyph: &&Glyph| {
            glyph.text_range.start < digits.end && glyph.text_range.end > digits.start
        };
        let old: f32 = (run.glyphs.iter().filter(replaced))
            .map(|glyph| glyph.advance)
            .sum();
        // The spaces around the digits stay.
        let trailing = run.text.len() - digits.end;
        let text = &self.padded[1 - digits.start..self.padded.len() - 1 + trailing];
        let shown = digits.start..digits.start + self.digits().len();
        let new = self.glyphs(run, &digits, spacing)?;
        let extra = new.iter().map(|glyph| glyph.advance).sum::<f32>() - old;

        let is_alone = self.marks.get(&mark).is_some_and(|mark| mark.pieces == 1);
        let own_box = page
            .fragments()
            .filter(|_| is_alone && !run.vertical)
            .find(|part| part.kind() == FragmentKind::Box && source(part.node()) == Some(mark));
        let own_box =
            own_box.and_then(|part| Some((page.computed(part.node())?, part.content_rect()?)));
        // The part of the extra width that goes to the left.
        let share = match &own_box {
            Some((style, _)) if style.display != DisplayValue::Inline => align(style),
            _ => 0.0,
        };
        let left = run.origin.0 - extra * share;
        let right = left + run.advance + extra;
        let fits = extra <= TOLERANCE
            || own_box.is_some_and(|(style, content)| {
                style.display == DisplayValue::InlineBlock
                    && left >= content.x - TOLERANCE
                    && right <= content.x + content.width + TOLERANCE
            });

        let first = run.glyphs.iter().position(|glyph| replaced(&glyph))?;
        let count = run.glyphs.iter().filter(replaced).count();
        run.glyphs.splice(first..first + count, new);
        for glyph in run.glyphs.iter_mut().skip(first + self.digits().len()) {
            glyph.text_range = shown.end..text.len();
        }
        run.text = text;
        run.origin.0 = left;
        run.advance += extra;
        if extra > 0.0 {
            for line in &mut run.decorations {
                line.x_start -= extra * share;
                line.x_end += extra * (1.0 - share);
            }
        }
        Some(fits)
    }

    /// The number in the font of `run`, in place of its `digits` and with
    /// `spacing` between them. `None` when the font does not have them.
    fn glyphs(
        &self,
        run: &PositionedGlyphRun<'_>,
        digits: &Range<usize>,
        spacing: f32,
    ) -> Option<Vec<Glyph>> {
        let at =
            |start: usize| (run.glyphs.iter()).find(|glyph| glyph.text_range == (start..start + 1));
        let (first, last) = (at(digits.start)?, at(digits.end - 1)?);
        let font = skrifa::FontRef::from_index(run.font.data.as_bytes(), run.font.index).ok()?;
        let coords: Vec<NormalizedCoord> = (run.normalized_coords.iter())
            .map(|&bits| NormalizedCoord::from_bits(bits))
            .collect();
        let shape = |character: char| {
            let id = font.charmap().map(character)?;
            let metrics = font.glyph_metrics(Size::new(run.font_size), LocationRef::new(&coords));
            // Raikiri shapes text in units of 1/64 px.
            let advance = (metrics.advance_width(id)? * 64.0).round() / 64.0;
            Some((id.to_u32(), advance))
        };
        // Raikiri puts half of the spacing on either side of a character. How
        // much of it is left before and after the text depends on what is
        // next to that.
        let half = spacing / 2.0;
        let before = first.x_offset;
        let (id, advance) = shape(run.text[..digits.end].chars().next_back()?)?;
        let after = if last.id == id {
            last.advance - advance - if digits.len() > 1 { half } else { before }
        } else {
            0.0
        };
        // Upright digits in vertical text are all as high.
        let upright = run.vertical && run.glyph_transform.is_none();
        (self.digits().char_indices())
            .map(|(at, digit)| {
                let (id, advance) = shape(digit)?;
                let mut glyph = first.clone();
                glyph.id = id;
                if !upright {
                    let is_last = at + 1 == self.digits().len();
                    glyph.x_offset = if at == 0 { before } else { half };
                    glyph.advance = glyph.x_offset + advance + if is_last { after } else { half };
                }
                glyph.text_range = digits.start + at..digits.start + at + 1;
                Some(glyph)
            })
            .collect()
    }

    /// What to report about the number, given what was `drawn`.
    pub(crate) fn warnings(&self, drawn: Drawn) -> Vec<Warning> {
        let mut warnings = Vec::new();
        let mut add = |message: String, pages: BTreeSet<u32>| {
            warnings.push(info::warning(WarningKind::PageTotal, message, pages));
        };
        for value in &self.unknown {
            add(
                format!("{ATTRIBUTE}=\"{value}\" is not a value fulgur can fill in"),
                BTreeSet::new(),
            );
        }
        if !drawn.counter.is_empty() {
            add(
                format!(
                    "counter(pages) is not the number of pages outside page margin boxes: \
                     put {ATTRIBUTE}=\"{VALUE}\" on the element to show that"
                ),
                drawn.counter,
            );
        }
        let is_missing =
            (self.marks.iter()).any(|(node, mark)| !mark.hidden && !drawn.shown.contains(node));
        if is_missing || !drawn.kept.is_empty() {
            add(
                format!(
                    "an element with {ATTRIBUTE}=\"{VALUE}\" does not show the number of \
                     pages: its text must be visible and only digits, such as 00"
                ),
                drawn.kept,
            );
        }
        if !drawn.tight.is_empty() {
            add(
                format!(
                    "the number of pages, {}, is wider than the room for it: put more digits \
                     in the element with {ATTRIBUTE}=\"{VALUE}\", or make it a wider inline \
                     block",
                    self.digits()
                ),
                drawn.tight,
            );
        }
        warnings
    }

    /// The warning for a heading at `node` whose text has the stand-in instead
    /// of the number. A label of the document's own is left alone.
    pub(crate) fn heading_warning(
        &self,
        dom: DomView<'_>,
        node: NodeId,
        heading: &HeadingInfo,
    ) -> Option<Warning> {
        if !self.around.contains(&node) && !self.marked.contains_key(&node) {
            return None;
        }
        let text = dom.text_content(node);
        let is_same = (text.split_whitespace()).eq(heading.text.split_whitespace());
        is_same.then(|| {
            let message = format!(
                "the text of the heading \"{}\" does not have the number of pages, in \
                 bookmarks and in the render information",
                heading.text
            );
            info::warning(WarningKind::PageTotal, message, [heading.page])
        })
    }
}

/// The digits of `text`, when it has nothing else but a space on either side.
fn digits(text: &str) -> Option<Range<usize>> {
    let start = usize::from(text.starts_with(' '));
    let end = text.len() - usize::from(text.ends_with(' '));
    let digits = text.get(start..end)?;
    let is_digits = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    is_digits.then_some(start..end)
}

/// The part of the free space of a line that `style` puts on the left.
fn align(style: &ComputedValues) -> f32 {
    let is_rtl = style.direction == Direction::Rtl;
    match style.text_align {
        TextAlign::Center | TextAlign::InternalCenter => 0.5,
        TextAlign::Right => 1.0,
        TextAlign::Left => 0.0,
        TextAlign::End => f32::from(!is_rtl),
        _ => f32::from(is_rtl),
    }
}

/// Whether the document does not show the element at `node`.
fn is_hidden(page: &Page<'_>, dom: DomView<'_>, node: NodeId) -> bool {
    let is_invisible =
        (page.computed(node)).is_some_and(|style| style.visibility != Visibility::Visible);
    is_invisible
        || std::iter::successors(Some(node), |&node| dom.parent(node)).any(|node| {
            (page.computed(node)).is_some_and(|style| style.display == DisplayValue::None)
        })
}
