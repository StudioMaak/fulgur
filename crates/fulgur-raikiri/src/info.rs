//! Collects the [`RenderInfo`] of a document while it is drawn.

use crate::orientation::degrees;
use crate::page_total;
use crate::paint::{RootSpace, navigation::PageLink};
use fulgur_core::Result;
use fulgur_core::info::{
    ATTACHMENT_NAME, Area, ElementInfo, HeadingInfo, LinkInfo, PageInfo, RenderInfo, Warning,
    WarningKind,
};
use fulgur_core::units::F32Units;
use krilla::embed::{AssociationKind, EmbeddedFile, MimeType};
use raikiri_html::{DocumentLayout, DomView, FragmentKind, NodeId, Page};
use raikiri_traits::{RenderWarning, ResourceKind, WarningKind as LayoutWarning};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

fn pt(px: f32) -> f32 {
    px.as_px().in_pt().to_f32()
}

/// Everything about `document` that is known before it is drawn.
pub(crate) fn of_layout(document: &DocumentLayout, headings: Vec<HeadingInfo>) -> RenderInfo {
    let mut info = RenderInfo::new(document.pages().map(|page| page_info(&page)).collect());
    info.elements = elements(document);
    info.headings = headings;
    info.warnings = warnings(document);
    info
}

fn page_info(page: &Page<'_>) -> PageInfo {
    let geometry = page.geometry();
    let (page_box, margins) = (geometry.page_box, geometry.margins);
    let mut info = PageInfo::default();
    info.number = page.index() + 1;
    info.name = page.name().map(str::to_owned);
    info.width = pt(page_box.width);
    info.height = pt(page_box.height);
    info.margin.top = pt(margins.top);
    info.margin.right = pt(margins.right);
    info.margin.bottom = pt(margins.bottom);
    info.margin.left = pt(margins.left);
    info.rotation = degrees(page.page_style().page_orientation()).unwrap_or(0);
    info
}

/// The first element of each `id` in document order.
fn ids(dom: DomView<'_>) -> Vec<(NodeId, String)> {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    let mut pending = vec![dom.root()];
    while let Some(node) = pending.pop() {
        if let Some(id) = dom.attr(node, "id").filter(|id| !id.is_empty())
            && seen.insert(id)
        {
            ids.push((node, id.to_owned()));
        }
        let first = pending.len();
        pending.extend(dom.children(node));
        pending[first..].reverse();
    }
    ids
}

fn elements(document: &DocumentLayout) -> Vec<ElementInfo> {
    let Some(first) = document.page(0) else {
        return Vec::new();
    };
    let ids = ids(first.dom());
    let mut areas: HashMap<NodeId, Vec<Area>> =
        ids.iter().map(|(node, _)| (*node, Vec::new())).collect();
    let mut spaces = Vec::new();
    for page in document.pages() {
        let space = RootSpace::of_page(&page);
        spaces.push(space);
        for fragment in page.fragments() {
            if matches!(fragment.kind(), FragmentKind::Box | FragmentKind::Replaced)
                && let Some(areas) = areas.get_mut(&fragment.node())
                && let Some(transform) = page.paint_transform(fragment.node())
            {
                let rect = fragment.rect();
                let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
                let corners = [
                    (rect.x, rect.y),
                    (right, rect.y),
                    (right, bottom),
                    (rect.x, bottom),
                ]
                .map(|corner| space.apply(transform.apply(corner)));
                areas.extend(area(page.index(), corners.into_iter().flatten(), pt));
            }
        }
    }
    ids.into_iter()
        .filter_map(|(node, id)| {
            let anchor = document.anchors().get(&id)?;
            let space = spaces.get(anchor.page_index as usize)?;
            let (x, y) = space.apply(anchor.point)?;
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            let mut info = ElementInfo::default();
            info.id = id;
            info.page = anchor.page_index + 1;
            info.x = pt(x);
            info.y = pt(y);
            info.areas = areas.remove(&node).unwrap_or_default();
            Some(info)
        })
        .collect()
}

/// The rectangle around `points` on the page with `index`. `to_pt` converts
/// their unit.
fn area(
    index: u32,
    points: impl Iterator<Item = (f32, f32)>,
    to_pt: impl Fn(f32) -> f32,
) -> Option<Area> {
    let around = points.fold(None, |around: Option<[f32; 4]>, (x, y)| {
        let [left, top, right, bottom] = around.unwrap_or([x, y, x, y]);
        Some([left.min(x), top.min(y), right.max(x), bottom.max(y)])
    });
    let [left, top, right, bottom] = around?;
    if ![left, top, right, bottom]
        .iter()
        .all(|value| value.is_finite())
    {
        return None;
    }
    let mut area = Area::default();
    area.page = index + 1;
    area.x = to_pt(left);
    area.y = to_pt(top);
    area.width = to_pt(right - left);
    area.height = to_pt(bottom - top);
    Some(area)
}

/// `link` on the page with `index`, which goes to `target_page`.
pub(crate) fn link(link: &PageLink, index: u32, target_page: Option<usize>) -> LinkInfo {
    use crate::paint::navigation::Href;
    let mut info = LinkInfo::default();
    info.href = match &link.href {
        Href::Internal(name) => format!("#{name}"),
        Href::External(url) => url.clone(),
    };
    info.target_page = target_page.and_then(|page| u32::try_from(page + 1).ok());
    info.areas = link
        .areas
        .iter()
        .filter_map(|part| {
            let corners = krilla::geom::Quadrilateral::from(*part).0;
            area(
                index,
                corners.iter().map(|corner| (corner.x, corner.y)),
                |pt| pt,
            )
        })
        .collect();
    info
}

/// A warning of `kind` on `pages`, given by their numbers.
fn warning(kind: WarningKind, message: String, pages: impl IntoIterator<Item = u32>) -> Warning {
    let mut warning = Warning::default();
    warning.kind = kind;
    warning.message = message;
    warning.pages = pages.into_iter().collect();
    warning
}

fn warnings(document: &DocumentLayout) -> Vec<Warning> {
    let mut pages: HashMap<NodeId, BTreeSet<u32>> = document
        .warnings()
        .iter()
        .filter_map(|warning| Some((warning.node_id?, BTreeSet::new())))
        .collect();
    if !pages.is_empty() {
        for page in document.pages() {
            for fragment in page.fragments() {
                if let Some(pages) = pages.get_mut(&fragment.node()) {
                    pages.insert(page.index() + 1);
                }
            }
        }
    }
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    for warning in document.warnings() {
        let pages = warning.node_id.and_then(|node| pages.get(&node));
        let warning = layout_warning(warning, pages.into_iter().flatten().copied().collect());
        let key = (
            warning.message.clone(),
            warning.url.clone(),
            warning.pages.clone(),
        );
        if seen.insert(key) {
            warnings.push(warning);
        }
    }
    warnings
}

/// `url` as it is reported: a `data:` URL without its data, which can be a
/// whole font or image.
fn short_url(url: &url::Url) -> String {
    match url.as_str().split_once(',') {
        Some((kind, _)) if url.scheme() == "data" => format!("{kind},…"),
        _ => url.to_string(),
    }
}

fn layout_warning(warning: &RenderWarning, pages: Vec<u32>) -> Warning {
    let resource = |kind: &ResourceKind| match kind {
        ResourceKind::Image | ResourceKind::Svg => WarningKind::ImageNotLoaded,
        _ => WarningKind::ResourceNotLoaded,
    };
    let (kind, url) = match &warning.kind {
        LayoutWarning::NetworkFallback { url } => {
            // The kind of the resource is only in the text.
            let kind = if warning.details.starts_with("CSS background image") {
                WarningKind::ImageNotLoaded
            } else {
                WarningKind::ResourceNotLoaded
            };
            (kind, Some(short_url(url)))
        }
        LayoutWarning::ResourceFallback { kind, url } => {
            (resource(kind), url.as_ref().map(short_url))
        }
        LayoutWarning::ResourceLimitExceeded { kind, .. } => (resource(kind), None),
        LayoutWarning::ResolverFallback { .. } => (WarningKind::ImageNotLoaded, None),
        LayoutWarning::TextRunsOmitted => (WarningKind::TextNotDrawn, None),
        LayoutWarning::PaintOrderApproximated
        | LayoutWarning::FloatRelayoutLimitReached
        | LayoutWarning::UnresolvedTarget { .. }
        | LayoutWarning::TargetConvergenceExhausted { .. } => (WarningKind::Layout, None),
        LayoutWarning::HtmlParseError { .. } => (WarningKind::Html, None),
        _ => (WarningKind::Other, None),
    };
    let message = match &warning.kind {
        LayoutWarning::HtmlParseError { message } if warning.details.is_empty() => message,
        _ => &warning.details,
    };
    let mut reported = self::warning(kind, message.clone(), pages);
    reported.url = url;
    reported
}

/// The characters drawn without a glyph, and the numbers of their pages.
pub(crate) type MissingCharacters = BTreeMap<char, BTreeSet<u32>>;

pub(crate) fn missing_characters(missing: MissingCharacters) -> impl Iterator<Item = Warning> {
    missing.into_iter().map(|(character, pages)| {
        let code = u32::from(character);
        let message = format!("no font has the character {character} (U+{code:04X})");
        warning(WarningKind::MissingCharacter, message, pages)
    })
}

/// The links inside the document in `links` that go nowhere.
pub(crate) fn missing_targets(links: &[LinkInfo]) -> impl Iterator<Item = Warning> {
    let mut missing: BTreeMap<&str, BTreeSet<u32>> = BTreeMap::new();
    for link in links {
        if link.href.starts_with('#') && link.target_page.is_none() {
            let pages = link.areas.iter().map(|area| area.page);
            missing.entry(&link.href).or_default().extend(pages);
        }
    }
    missing.into_iter().map(|(href, pages)| {
        let message = format!("the document has no target for the link to {href}");
        let mut warning = warning(WarningKind::LinkTargetMissing, message, pages);
        warning.url = Some(href.to_owned());
        warning
    })
}

pub(crate) fn unsettled_page_total() -> Warning {
    warning(
        WarningKind::PageTotalUnsettled,
        page_total::UNSETTLED.into(),
        [],
    )
}

/// `info` as an attachment.
pub(crate) fn attachment(info: &RenderInfo) -> Result<EmbeddedFile> {
    Ok(EmbeddedFile {
        path: ATTACHMENT_NAME.into(),
        mime_type: MimeType::new("application/json"),
        description: Some("What fulgur rendered".into()),
        association_kind: AssociationKind::Supplement,
        data: info.to_json()?.into_bytes().into(),
        modification_date: None,
        compress: None,
        location: None,
    })
}
