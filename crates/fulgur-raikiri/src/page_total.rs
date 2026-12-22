//! The number of pages in the document body: `counter(pages)` in the
//! generated content of an element.
//!
//! Raikiri resolves the `pages` counter (CSS Paged Media 3 §7.1) in page
//! margin boxes. In the body it is a counter like any other, which nothing
//! sets, because the total is only known after layout. This module sets it on
//! the root element. The first layout runs with a two-digit placeholder, and
//! when the real total has two digits as well, those digits replace the
//! placeholder's glyphs while the pages are drawn.
//!
//! That is only done for a plain total: decimal digits between plain text in a
//! pseudo-element, and nothing in the stylesheets that could show the total
//! in another place or in another way. A document with anything else that may
//! show the total is laid out again with the real one, and so is one where
//! the digits would move the text around them.

use cssparser::{ParseError, Parser, ParserInput, Token};
use raikiri_dom::{Glyph, PositionedGlyphRun, RunSource};
use raikiri_html::{DocumentLayout, GeneratedKind, HtmlDocument, NodeId, Page};
use raikiri_style::property::{
    ContentComponent, ContentTextKeyword, CounterStyle, DisplayValue, TextTransform,
};
use raikiri_style::{ComputedValues, PseudoElem};
use raikiri_traits::{Dom, Element, Node};
use skrifa::MetadataProvider;
use std::collections::{HashMap, HashSet};

const COUNTER: &str = "pages";

/// The total the first layout runs with: two times the same digit, so that
/// a run that shows only part of it is noticed.
const PLACEHOLDER: u32 = 88;
const PLACEHOLDER_TEXT: &str = "88";
const PLACEHOLDER_DIGIT: char = '8';

/// How often a document is laid out at most. The total can change the number
/// of pages it counts, and then need not settle.
const MAX_LAYOUTS: u32 = 4;

/// Said when the document is drawn with a wrong total.
pub(crate) const UNSETTLED: &str = "counter(pages) may show a wrong total: the document \
     changes that counter, or the right total changes the number of pages";

/// The total one layout runs with.
#[derive(Clone, Copy)]
pub(crate) struct Attempt {
    total: u32,
    layouts: u32,
    reach: Reach,
}

/// Where the counter is set.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// On the root element, which is enough for most documents.
    Root,
    /// On every element, `::before` and `::after`.
    Everywhere,
    /// Nowhere: the document has a counter named `pages` of its own.
    Nowhere,
}

impl Attempt {
    pub(crate) fn first() -> Self {
        Self {
            total: PLACEHOLDER,
            layouts: 1,
            reach: Reach::Root,
        }
    }

    fn is_placeholder(self) -> bool {
        self.layouts == 1
    }

    fn with_total(self, total: u32) -> Self {
        Self {
            total,
            layouts: self.layouts + 1,
            ..self
        }
    }

    /// The attempt to parse the document for instead, when this one does not
    /// set the counter in the right places.
    pub(crate) fn reaching(self, usage: &Usage) -> Option<Self> {
        let reach = match self.reach {
            Reach::Nowhere => return None,
            _ if usage.own_counter => Reach::Nowhere,
            // Where the total is not known to be shown, any element may.
            Reach::Root if !usage.reached || matches!(usage.shown, Shown::Otherwise) => {
                Reach::Everywhere
            }
            _ => return None,
        };
        Some(Self { reach, ..self })
    }

    /// A user-origin rule that sets the counter for the whole document.
    ///
    /// `counter-set` applies after `counter-reset` and `counter-increment`,
    /// so counters the document resets on its root are left alone. A
    /// `counter-set` of the document itself takes the place of this one; then
    /// the counter is set everywhere, so that an element is only missed when
    /// the document has a `counter-set` for it and its pseudo-element both.
    pub(crate) fn stylesheet(self) -> String {
        let selector = match self.reach {
            Reach::Root => ":where(html)",
            Reach::Everywhere => ":where(*), :where(*)::before, :where(*)::after",
            Reach::Nowhere => return String::new(),
        };
        format!(
            "@layer {{ {selector} {{ counter-set: {COUNTER} {} }} }}",
            self.total
        )
    }

    /// Whether `style` sets the counter to the total of this attempt.
    fn is_set_by(self, style: &ComputedValues) -> bool {
        // An element without a box has no effect on counters.
        !matches!(style.display, DisplayValue::None | DisplayValue::Contents)
            && (style.counter_set.iter())
                .any(|(name, value)| name == COUNTER && u32::try_from(*value) == Ok(self.total))
    }

    /// Whether `style` has a counter named `pages` that is not of this module.
    fn is_changed_by(self, style: &ComputedValues) -> bool {
        style.counter_reset.iter().any(|(name, _)| name == COUNTER)
            || style
                .counter_increment
                .iter()
                .any(|(name, _)| name == COUNTER)
            || (style.counter_set.iter())
                .any(|(name, value)| name == COUNTER && u32::try_from(*value) != Ok(self.total))
    }
}

type Source = (NodeId, GeneratedKind);

/// How the body of a document uses the page total.
pub(crate) struct Usage {
    shown: Shown,
    /// Whether the counter is set wherever the total is shown.
    reached: bool,
    /// Whether the document has a counter named `pages` of its own.
    own_counter: bool,
}

enum Shown {
    /// Not at all.
    Nowhere,
    /// Only in these pseudo-elements, as decimal digits between plain text.
    Digits {
        sources: HashSet<Source>,
        in_running_element: bool,
    },
    /// In some way that the digits cannot be filled in for.
    Otherwise,
    /// Not at all: the document has a counter `pages` of its own, which is
    /// shown instead. Whether that is the total is not known.
    Overridden,
}

impl Usage {
    /// The use of the total in `document`, parsed for `attempt`.
    /// `bundled_css` holds the stylesheets the caller added to the document's
    /// own, and `labels` says whether bookmark labels are read.
    pub(crate) fn of(
        document: &HtmlDocument,
        bundled_css: &[String],
        labels: bool,
        attempt: Attempt,
    ) -> Self {
        let mut usage = Self {
            shown: Shown::Nowhere,
            reached: true,
            own_counter: false,
        };
        let cascade = document.cascade();
        let style_of = |node: NodeId| cascade.computed.get(node.0 as usize);
        if attempt.reach == Reach::Nowhere {
            usage.shown = Shown::Overridden;
            return usage;
        }
        // The elements that show the total, with the style of the
        // pseudo-element that does. Not all of them when `elsewhere` is set.
        let mut users = Vec::new();
        let mut sources = HashSet::new();
        let mut fillable = true;
        for ((node, pseudo), style) in &cascade.pseudo {
            // It styles the text of a pseudo-element at the start of a line.
            if *pseudo == PseudoElem::FirstLine || *pseudo == PseudoElem::FirstLetter {
                fillable &= plain_digits(style);
            }
            let content = &style.content;
            let in_alt = content.alt().is_some_and(|alt| alt.iter().any(shows_total));
            if !in_alt && !content.iter().any(shows_total) {
                continue;
            }
            let node = NodeId(node.0);
            users.push((node, Some(&**style)));
            let kind = match pseudo {
                PseudoElem::Before => GeneratedKind::Before,
                PseudoElem::After => GeneratedKind::After,
                PseudoElem::Marker => GeneratedKind::Marker,
                _ => {
                    fillable = false;
                    continue;
                }
            };
            fillable &= !in_alt && content.iter().all(keeps_digits_apart) && plain_digits(style);
            sources.insert((node, kind));
        }
        for (index, style) in cascade.computed.iter().enumerate() {
            for (_, value) in style.string_set.iter() {
                if value.iter().any(shows_total) {
                    fillable = false;
                    users.push((NodeId(index as u64), None));
                }
                // The text of a pseudo-element can be copied to other places.
                fillable &= !value.iter().any(|item| {
                    matches!(item, ContentComponent::Content { keyword }
                        if *keyword != ContentTextKeyword::Text)
                });
            }
        }

        let css = Mentions::of(document, bundled_css, labels, !users.is_empty());
        // The text of a stylesheet that a bundled one imports is not known.
        let unread = bundled_css.iter().any(|css| contains(css, "@import"));
        // The cascade read here has the default print viewport. Layout runs
        // it again for the page size, and a rule behind a media feature can
        // then apply differently.
        let conditional = css.media_feature && css.counter;
        let in_label = labels && css.counter_in_label;
        let elsewhere = conditional || in_label || unread;
        if users.is_empty() && !elsewhere {
            return usage;
        }

        usage.own_counter = (cascade.computed.iter())
            .chain(cascade.pseudo.values().map(|style| &**style))
            .any(|style| attempt.is_changed_by(style))
            || (css.media_feature && css.own_counter);
        let parents = parents(document);
        let running = in_running_elements(document);
        // Raikiri lays a running element out apart from the document, without
        // the counters of its ancestors.
        let sets = |node: NodeId| style_of(node).is_some_and(|style| attempt.is_set_by(style));
        let set_for = |mut node: NodeId| loop {
            if sets(node) {
                return true;
            }
            match parents.get(&node) {
                Some(parent) if running.contains(&node) == running.contains(parent) => {
                    node = *parent;
                }
                _ => return false,
            }
        };
        usage.reached = users.iter().all(|(node, pseudo)| {
            pseudo.is_some_and(|style| attempt.is_set_by(style)) || set_for(*node)
        }) && (!in_label || root_element(document).is_some_and(sets));
        usage.shown = if elsewhere || !fillable || css.copies_text {
            Shown::Otherwise
        } else {
            Shown::Digits {
                sources,
                in_running_element: users.iter().any(|(node, _)| running.contains(node)),
            }
        };
        usage
    }
}

#[cfg(test)]
impl Usage {
    pub(crate) fn is_nowhere(&self) -> bool {
        matches!(self.shown, Shown::Nowhere)
    }
}

/// The root element of `document`.
fn root_element(document: &HtmlDocument) -> Option<NodeId> {
    let dom = document.dom();
    dom.child_ids(dom.root_id()).into_iter().find(|&node| {
        dom.node(node)
            .is_some_and(|node| node.as_element().is_some())
    })
}

/// The parent of every node of `document`.
fn parents(document: &HtmlDocument) -> HashMap<NodeId, NodeId> {
    let dom = document.dom();
    let mut parents = HashMap::new();
    let mut pending = vec![dom.root_id()];
    while let Some(parent) = pending.pop() {
        for node in dom.child_ids(parent) {
            parents.insert(node, parent);
            pending.push(node);
        }
    }
    parents
}

/// The running elements of `document` and everything inside them.
fn in_running_elements(document: &HtmlDocument) -> HashSet<NodeId> {
    let dom = document.dom();
    let mut pending: Vec<NodeId> = document
        .cascade()
        .computed
        .iter()
        .enumerate()
        .filter(|(_, style)| !style.running_templates.is_empty())
        .map(|(index, _)| NodeId(index as u64))
        .collect();
    let mut inside = HashSet::new();
    while let Some(node) = pending.pop() {
        if inside.insert(node) {
            pending.extend(dom.child_ids(node));
        }
    }
    inside
}

/// What the text of stylesheets says about the total, where the cascade does
/// not tell.
#[derive(Default)]
struct Mentions {
    /// A query with a feature, such as `@media (width > 10cm)`.
    media_feature: bool,
    /// The counter `pages`, or one named by a variable, outside `@page` rules.
    counter: bool,
    /// A counter `pages` that the document changes, outside `@page` rules.
    own_counter: bool,
    /// The counter `pages`, or a variable, in a `bookmark-label`.
    counter_in_label: bool,
    /// A function that copies the text of a pseudo-element.
    copies_text: bool,
}

/// Whether `text` contains `word`, which is in lower case, in any case.
fn contains(text: &str, word: &str) -> bool {
    text.as_bytes()
        .windows(word.len())
        .any(|part| part.eq_ignore_ascii_case(word.as_bytes()))
}

/// How deep blocks in a stylesheet are followed.
const MAX_CSS_DEPTH: u32 = 64;

#[derive(Clone, Copy, Default)]
struct Block {
    depth: u32,
    in_page_rule: bool,
    in_label: bool,
    /// In a function that shows a counter.
    in_counter: bool,
}

impl Mentions {
    /// What the stylesheets of `document` say, and with `labels` its `style`
    /// attributes. `used` tells that the cascade shows the total somewhere.
    fn of(document: &HtmlDocument, bundled_css: &[String], labels: bool, used: bool) -> Self {
        let mut css = Self::default();
        let sheets = document.stylesheet_sources();
        let texts = || {
            sheets
                .iter()
                .flat_map(|sheet| &sheet.parts)
                .map(|part| part.source.as_str())
                .chain(bundled_css.iter().map(String::as_str))
        };
        // Most documents do not need the closer look. A backslash can hide
        // the name, and a variable can hold it.
        let may_show =
            |text: &str| text.contains(COUNTER) || text.contains('\\') || contains(text, "var(");
        if used || texts().any(may_show) {
            css.media_feature = sheets
                .iter()
                .flat_map(|sheet| {
                    let parts = sheet.parts.iter().flat_map(|part| &part.media);
                    sheet.media.iter().chain(parts)
                })
                .any(|media| media.contains('('));
            texts().for_each(|text| css.read(text));
        }
        css.read_style_attributes(document, labels);
        css
    }

    fn read(&mut self, css: &str) {
        self.read_block(
            &mut Parser::new(&mut ParserInput::new(css)),
            Block::default(),
        );
    }

    /// Read the `style` attributes that can hold the counter, and with
    /// `labels` those that can hold a bookmark label.
    fn read_style_attributes(&mut self, document: &HtmlDocument, labels: bool) {
        let dom = document.dom();
        let mut pending = vec![dom.root_id()];
        while let Some(node) = pending.pop() {
            if let Some(node) = dom.node(node)
                && let Some(element) = node.as_element()
                && let Some(style) = element.attr("style")
                && (style.contains(COUNTER)
                    || style.contains('\\')
                    || (labels && contains(style, "bookmark-label")))
            {
                self.read(style);
            }
            pending.extend(dom.child_ids(node));
        }
    }

    /// Note the total, or what may be the total, in `block`.
    fn show_total(&mut self, block: Block) {
        self.counter |= !block.in_page_rule;
        self.counter_in_label |= block.in_label;
    }

    fn read_block(&mut self, parser: &mut Parser<'_, '_>, block: Block) {
        if block.depth > MAX_CSS_DEPTH {
            *self = Self {
                media_feature: true,
                counter: true,
                own_counter: true,
                counter_in_label: true,
                copies_text: true,
            };
            return;
        }
        let mut in_label = block.in_label;
        let mut in_counter_property = false;
        let mut at_rule = String::new();
        while let Ok(token) = parser.next().cloned() {
            let mut inner = Block {
                depth: block.depth + 1,
                in_label,
                ..block
            };
            match token {
                Token::AtKeyword(name) => {
                    at_rule = name.to_ascii_lowercase();
                    continue;
                }
                Token::Semicolon => {
                    at_rule.clear();
                    in_label = false;
                    in_counter_property = false;
                    continue;
                }
                Token::Ident(name) => {
                    in_label |= name.eq_ignore_ascii_case("bookmark-label");
                    in_counter_property |= ["counter-reset", "counter-increment", "counter-set"]
                        .iter()
                        .any(|property| name.eq_ignore_ascii_case(property));
                    self.own_counter |=
                        *name == *COUNTER && in_counter_property && !block.in_page_rule;
                    if *name == *COUNTER && block.in_counter {
                        self.show_total(block);
                    }
                    continue;
                }
                Token::Function(name) => {
                    let is = |names: &[&str]| names.iter().any(|of| name.eq_ignore_ascii_case(of));
                    if is(&["var"]) && (block.in_counter || in_label) {
                        self.show_total(inner);
                    }
                    inner.in_counter |=
                        is(&["counter", "counters", "target-counter", "target-counters"]);
                    self.copies_text |= name.eq_ignore_ascii_case("target-text");
                    if name.eq_ignore_ascii_case("content") {
                        self.copies_text |= parser
                            .parse_nested_block(|parser| -> Result<bool, ParseError<'_, ()>> {
                                Ok(parser
                                    .expect_ident()
                                    .is_ok_and(|text| !text.eq_ignore_ascii_case("text")))
                            })
                            .unwrap_or(true);
                        continue;
                    }
                }
                Token::ParenthesisBlock => {
                    self.media_feature |=
                        ["media", "import", "container"].contains(&at_rule.as_str());
                }
                Token::CurlyBracketBlock => {
                    inner.in_page_rule |= at_rule == "page";
                    at_rule.clear();
                }
                Token::SquareBracketBlock => {}
                _ => continue,
            }
            let _ = parser.parse_nested_block(|parser| -> Result<(), ParseError<'_, ()>> {
                self.read_block(parser, inner);
                Ok(())
            });
        }
    }
}

/// Whether `item` shows the page total.
fn shows_total(item: &ContentComponent) -> bool {
    match item {
        ContentComponent::Counter { name, .. }
        | ContentComponent::Counters { name, .. }
        | ContentComponent::TargetCounter { name, .. }
        | ContentComponent::TargetCounters { name, .. } => name == COUNTER,
        _ => false,
    }
}

/// Whether `item` is the total in decimal digits, or text that cannot be
/// mistaken for the placeholder.
fn keeps_digits_apart(item: &ContentComponent) -> bool {
    match item {
        ContentComponent::Counter { name, style } => {
            name == COUNTER && *style == CounterStyle::Decimal
        }
        ContentComponent::Literal(text) => !text.contains(PLACEHOLDER_DIGIT),
        _ => false,
    }
}

/// Whether `style` shows digits as the characters they are, with the glyphs
/// the font has for them by default. Another style can change one digit and
/// not the next, as `slashed-zero` does.
fn plain_digits(style: &ComputedValues) -> bool {
    let initial = ComputedValues::initial();
    matches!(
        style.text_transform,
        TextTransform::None
            | TextTransform::Capitalize
            | TextTransform::Uppercase
            | TextTransform::Lowercase
    ) && style.font_feature_settings == initial.font_feature_settings
        && style.font_variant_numeric == initial.font_variant_numeric
        && style.font_variant_position == initial.font_variant_position
        && style.font_variant_caps == initial.font_variant_caps
        && style.font_variant_east_asian == initial.font_variant_east_asian
}

/// What to do with a finished layout.
pub(crate) enum Plan {
    /// Draw it, filling in the total where there is one to fill in.
    Draw(Option<Fill>),
    /// Lay the document out again.
    Again(Attempt),
    /// Draw it although it shows a wrong total: laying it out with the right
    /// one changes the number of pages every time, or the document hides the
    /// counter.
    Unsettled,
}

/// Decide whether `document`, laid out by `attempt`, can be drawn.
pub(crate) fn plan(document: &DocumentLayout, usage: Usage, attempt: Attempt) -> Plan {
    let pages = document.page_count();
    if matches!(usage.shown, Shown::Overridden) {
        return Plan::Unsettled;
    }
    // Layout has the last word on where the total is shown. A later attempt
    // is only made for a total that is shown, whatever `usage` says.
    let stray = attempt.is_placeholder() && shows_stray_placeholder(document, &usage.shown);
    if attempt.is_placeholder() && matches!(usage.shown, Shown::Nowhere) && !stray {
        return Plan::Draw(None);
    }
    if pages == attempt.total {
        return if usage.reached {
            Plan::Draw(None)
        } else {
            Plan::Unsettled
        };
    }
    if attempt.is_placeholder()
        && usage.reached
        && !stray
        && let Shown::Digits {
            sources,
            in_running_element,
        } = usage.shown
        && let Some(fill) = Fill::new(sources, in_running_element, pages)
        && fill.fits(document)
    {
        return Plan::Draw(Some(fill));
    }
    if attempt.layouts >= MAX_LAYOUTS {
        return Plan::Unsettled;
    }
    let next = attempt.with_total(pages);
    Plan::Again(if stray {
        Attempt {
            reach: Reach::Everywhere,
            ..next
        }
    } else {
        next
    })
}

/// Whether generated text of `document` has the placeholder where `shown`
/// does not expect it. It can also be a number of the document itself, such
/// as that of a list item; then the next layout is the same but for that.
fn shows_stray_placeholder(document: &DocumentLayout, shown: &Shown) -> bool {
    let stray = |run: &PositionedGlyphRun<'_>, source: &dyn Fn(NodeId) -> Option<NodeId>| {
        let RunSource::Generated(node, kind) = run.source else {
            return false;
        };
        let expected = match shown {
            Shown::Digits { sources, .. } => {
                source(node).is_some_and(|node| sources.contains(&(node, kind)))
            }
            Shown::Nowhere => false,
            // Laid out again in any case.
            Shown::Otherwise | Shown::Overridden => true,
        };
        !expected && run.text.contains(PLACEHOLDER_TEXT)
    };
    document.pages().any(|page| {
        page.text_runs().iter().any(|run| stray(run, &Some))
            || page.margin_boxes().iter().any(|margin_box| {
                // An error here comes back when the page is drawn.
                let Ok(Some(running)) = page.margin_box_running_element(margin_box) else {
                    return false;
                };
                let source = |node| running.layout.source_node(node);
                let runs = running.layout.page().text_runs();
                runs.iter().any(|run| stray(run, &source))
            })
    })
}

/// The digits to draw in place of the placeholder.
pub(crate) struct Fill {
    in_running_element: bool,
    sources: HashSet<Source>,
    digits: String,
}

/// The new text and glyphs of a run.
pub(crate) struct Filled {
    index: usize,
    text: String,
    glyphs: Vec<Glyph>,
}

impl Fill {
    fn new(sources: HashSet<Source>, in_running_element: bool, pages: u32) -> Option<Self> {
        let digits = pages.to_string();
        (digits.len() == PLACEHOLDER_TEXT.len()).then_some(Self {
            in_running_element,
            sources,
            digits,
        })
    }

    /// Whether every placeholder drawn on the pages can be filled in.
    fn fits(&self, document: &DocumentLayout) -> bool {
        document.pages().all(|page| {
            self.fits_runs(&page.text_runs(), Some)
                && (!self.in_running_element || self.fits_margin_boxes(&page))
        })
    }

    fn fits_margin_boxes(&self, page: &Page<'_>) -> bool {
        page.margin_boxes().iter().all(|margin_box| {
            // An error here comes back when the page is drawn.
            let Ok(Some(running)) = page.margin_box_running_element(margin_box) else {
                return true;
            };
            self.fits_runs(&running.layout.page().text_runs(), |node| {
                running.layout.source_node(node)
            })
        })
    }

    fn fits_runs(
        &self,
        runs: &[PositionedGlyphRun<'_>],
        source: impl Fn(NodeId) -> Option<NodeId>,
    ) -> bool {
        self.fill(runs, source).is_some_and(|filled| {
            filled
                .iter()
                .all(|filled| shapes_alike(runs, filled).unwrap_or(false))
        })
    }

    /// The runs of `runs` that show the placeholder, with the digits in its
    /// place. `source` maps a node of the runs to the document's. `None` when
    /// some placeholder cannot be replaced glyph by glyph.
    pub(crate) fn fill(
        &self,
        runs: &[PositionedGlyphRun<'_>],
        source: impl Fn(NodeId) -> Option<NodeId>,
    ) -> Option<Vec<Filled>> {
        let mut filled = Vec::new();
        for (index, run) in runs.iter().enumerate() {
            let RunSource::Generated(node, kind) = run.source else {
                continue;
            };
            if !run.text.contains(PLACEHOLDER_DIGIT)
                || !source(node).is_some_and(|node| self.sources.contains(&(node, kind)))
            {
                continue;
            }
            filled.push(self.fill_run(index, run)?);
        }
        Some(filled)
    }

    fn fill_run(&self, index: usize, run: &PositionedGlyphRun<'_>) -> Option<Filled> {
        // A line break, `::first-letter` or clipped text can split the
        // placeholder over runs.
        let text = run.text.replace(PLACEHOLDER_TEXT, &self.digits);
        let placeholders = run.text.matches(PLACEHOLDER_TEXT).count();
        let digits = run.text.matches(PLACEHOLDER_DIGIT).count();
        if run.vertical || digits != placeholders * PLACEHOLDER_TEXT.len() {
            return None;
        }
        let font = skrifa::FontRef::from_index(run.font.data.as_bytes(), run.font.index).ok()?;
        let glyph = |digit: char| Some(font.charmap().map(digit)?.to_u32());
        let placeholder = glyph(PLACEHOLDER_DIGIT)?;
        let mut glyphs = run.glyphs.clone();
        for (at, _) in run.text.match_indices(PLACEHOLDER_DIGIT) {
            let mut shown = glyphs
                .iter_mut()
                .filter(|glyph| glyph.text_range.contains(&at));
            let (Some(shown), None) = (shown.next(), shown.next()) else {
                return None;
            };
            // Another glyph than the character's own means that the font
            // shaped the text around it.
            if shown.text_range.len() != 1 || shown.id != placeholder {
                return None;
            }
            shown.id = glyph(char::from(text.as_bytes()[at]))?;
        }
        Some(Filled {
            index,
            text,
            glyphs,
        })
    }
}

/// Whether the font places `filled` as it placed the placeholder: it can kern
/// the digits of the total, or have another glyph for some of them. `None`
/// when that cannot be told.
fn shapes_alike(runs: &[PositionedGlyphRun<'_>], filled: &Filled) -> Option<bool> {
    let run = &runs[filled.index];
    // The text next to the run can kern with it.
    let neighbour = |index: Option<usize>| {
        index
            .and_then(|index| runs.get(index))
            .filter(|other| other.font.id == run.font.id)
            .map_or("", |other| other.text)
    };
    let before = neighbour(filled.index.checked_sub(1));
    let after = neighbour(filled.index.checked_add(1));
    // Runs come in visual order, where the neighbours can be swapped.
    if [before, run.text, after]
        .iter()
        .any(|text| has_right_to_left(text))
    {
        return None;
    }
    let font = harfrust::Font::new(run.font.data.to_arc(), run.font.index)?;
    let font = font
        .instance_builder()
        .normalized_coords(
            run.normalized_coords
                .iter()
                .map(|&bits| harfrust::font::NormalizedCoord::from_bits(bits)),
        )
        .build();
    let font = harfrust::ShaperFont::new(&font);
    let shape = |text: &str| {
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(&[before, text, after].concat());
        buffer.guess_segment_properties();
        harfrust::shape(&font, &mut buffer, harfrust::ShapeOptions::default()).ok()?;
        Some(buffer)
    };
    let (placeholder, total) = (shape(run.text)?, shape(&filled.text)?);
    let glyphs = |buffer: &harfrust::Buffer| -> Vec<_> {
        buffer
            .glyph_infos()
            .iter()
            .zip(buffer.glyph_positions())
            .map(|(info, at)| {
                let id = info.glyph_id;
                ((info.cluster, at.x_advance, at.x_offset, at.y_offset), id)
            })
            .collect()
    };
    let (placeholder, total) = (glyphs(&placeholder), glyphs(&total));
    let digits: HashSet<usize> = run
        .text
        .match_indices(PLACEHOLDER_DIGIT)
        .map(|(at, _)| before.len() + at)
        .collect();
    let nominal = |at: usize| {
        let digit = filled.text[at - before.len()..].chars().next()?;
        font.nominal_glyph(u32::from(digit))
    };
    Some(
        placeholder.len() == total.len()
            && placeholder.iter().zip(&total).all(|(old, new)| {
                let at = new.0.0 as usize;
                old.0 == new.0
                    && if digits.contains(&at) {
                        nominal(at).is_some_and(|glyph| glyph.to_u32() == new.1)
                    } else {
                        old.1 == new.1
                    }
            }),
    )
}

/// Whether `text` has a character of a script written from right to left, or
/// a control that changes the direction.
fn has_right_to_left(text: &str) -> bool {
    text.chars().any(|character| {
        matches!(character,
            '\u{590}'..='\u{8ff}'
            | '\u{200e}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{fb1d}'..='\u{fdff}'
            | '\u{fe70}'..='\u{feff}'
            | '\u{10800}'..='\u{10fff}'
            | '\u{1e800}'..='\u{1efff}')
    })
}

/// Put `filled` into the runs it was made from.
pub(crate) fn apply<'a>(runs: &mut [PositionedGlyphRun<'a>], filled: &'a [Filled]) {
    for change in filled {
        let run = &mut runs[change.index];
        run.text = &change.text;
        run.glyphs.clone_from(&change.glyphs);
    }
}
