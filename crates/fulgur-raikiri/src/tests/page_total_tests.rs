//! The number of pages in the document body.

use super::*;
use fulgur_core::info::{InfoOptions, RenderInfo, WarningKind};

const FONT: &[u8] = include_bytes!("../../../../examples/.fonts/NotoSans-Regular.ttf");

/// An empty marked element.
const MARKED: &str = "<b data-fulgur-value=pages></b>";

/// The bundled Noto Sans.
pub(super) fn bundle() -> AssetBundle {
    let mut bundle = AssetBundle::new();
    bundle.add_font_bytes(FONT.to_vec()).unwrap();
    bundle
}

/// A document of `pages` pages with `css` that starts with `body`.
fn document(pages: usize, css: &str, body: &str) -> String {
    let rest = "<p style='break-before:page'>x</p>".repeat(pages - 1);
    format!(
        "{CSS}<style>body {{ font-family: 'Noto Sans' }} b {{ font-weight: normal }} {css}</style>\
         {body}{rest}"
    )
}

fn render(html: &str) -> (Vec<u8>, RenderInfo) {
    render_with(html, &bundle())
}

fn render_with(html: &str, bundle: &AssetBundle) -> (Vec<u8>, RenderInfo) {
    let options = RenderOptions {
        assets: Some(bundle),
        system_fonts: false,
        ..Default::default()
    };
    let output = Renderer::new(options)
        .unwrap()
        .render_html_with_info(html, None, &Config::default(), InfoOptions::new())
        .unwrap();
    (output.pdf, output.info)
}

/// The text of the page with the number `page`, without white space.
fn text(pdf: &[u8], page: u32) -> String {
    let pdf = lopdf::Document::load_mem(pdf).unwrap();
    let text = pdf.extract_text(&[page]).unwrap();
    text.split_whitespace().collect()
}

/// The messages about the number of pages, with their pages.
fn reported(info: &RenderInfo) -> Vec<(&str, &[u32])> {
    (info.warnings.iter())
        .filter(|warning| warning.kind == WarningKind::PageTotal)
        .map(|warning| (warning.message.as_str(), warning.pages.as_slice()))
        .collect()
}

/// Check that `body`, where `TOTAL` is `marked`, looks as it does with
/// `typed` in its place and nothing to fill in.
#[track_caller]
fn assert_like(pages: usize, css: &str, body: &str, marked: &str, typed: &str) {
    let (pdf, info) = render(&document(pages, css, &body.replace("TOTAL", marked)));
    let (expected, _) = render(&document(pages, css, &body.replace("TOTAL", typed)));
    assert_eq!(reported(&info), [], "{css} {marked}");
    assert_eq!(text(&pdf, 1), text(&expected, 1), "{css} {marked}");
    assert!(pdf == expected, "{css} {marked}");
}

#[test]
fn a_marked_element_shows_the_number_as_if_it_were_typed() {
    for pages in [10, 12, 27, 99] {
        for marked in [
            "<b data-fulgur-value=pages>00</b>",
            "<b data-fulgur-value=pages><b>88</b></b>",
        ] {
            let typed = format!("<b>{pages}</b>");
            assert_like(pages, "", "<p>Total: TOTAL pages", marked, &typed);
        }
    }
}

#[test]
fn an_empty_element_has_room_for_two_digits() {
    let after = "i::after { content: '12' } i { font-style: normal }";
    assert_like(
        12,
        after,
        "<p>Total: TOTAL pages",
        "<b data-fulgur-value=pages></b>",
        "<i></i>",
    );
    let (pdf, info) = render(&document(3, "", &format!("<p>of {MARKED} pages")));
    assert_eq!(text(&pdf, 1), "of3pages");
    assert_eq!(reported(&info), []);
}

#[test]
fn the_counter_can_be_the_stand_in() {
    // How a document shows the number in a browser with Paged.js as well.
    let css = ".n { display: inline-block; min-width: 2ch }
               .n::after { content: counter(pages) } .t::after { content: '12' }";
    let marked = "<span class=n data-fulgur-value=pages></span>";
    assert_like(
        12,
        css,
        "<p>Total: TOTAL pages",
        marked,
        "<span class='n t'></span>",
    );
}

#[test]
fn the_number_keeps_the_alignment_of_its_box() {
    for align in ["left", "right", "center", "start", "end", "justify"] {
        for direction in ["ltr", "rtl"] {
            for (pages, stand_in, display) in [
                (3, "0", "inline-block"),
                (12, "0", "inline-block"),
                (112, "0", "inline-block"),
                (12, "000", "inline-block"),
                (12, "0000", "inline-block"),
                (3, "000", "block"),
                (12, "00", "table-cell"),
            ] {
                let css = format!(
                    "b {{ display: {display}; width: 5ch; padding: 0 5px 0 9px; border: 1px solid;
                     text-align: {align}; direction: {direction}; letter-spacing: 1px }}"
                );
                let typed = format!("<b>{pages}</b>");
                let marked = format!("<b data-fulgur-value=pages>{stand_in}</b>");
                assert_like(pages, &css, "TOTAL", &marked, &typed);
            }
        }
    }
}

#[test]
fn a_number_without_enough_room_is_reported() {
    let warns =
        |pages, css: &str, stand_in: &str| {
            let body = format!("<p>of <b data-fulgur-value=pages>{stand_in}</b> pages");
            let (pdf, info) = render(&document(pages, css, &body));
            assert!(text(&pdf, 1).contains(&pages.to_string()), "{css}");
            let reported = reported(&info);
            assert!(reported.iter().all(|(message, pages)| {
                message.contains("wider than the room") && *pages == [1]
            }));
            !reported.is_empty()
        };
    assert!(warns(112, "", "00"));
    assert!(warns(12, "", "0"));
    assert!(!warns(112, "", "000"));
    assert!(!warns(3, "", "000"));
    for align in ["left", "right", "center"] {
        let css = |display, width| {
            format!("b {{ display: {display}; width: {width}; text-align: {align} }}")
        };
        assert!(warns(112, &css("inline-block", "2ch"), "0"), "{align}");
        assert!(!warns(112, &css("inline-block", "3ch"), "0"), "{align}");
        // A float can be in the free space of a block.
        assert!(warns(112, &css("block", "3ch"), "0"), "{align}");
    }
    // Something else can be in the free space of the inline block.
    let box_before = "b { display: inline-block; width: 9ch } b::before { content: '';
                      display: inline-block; width: 1ch; height: 1ch }";
    assert!(warns(112, box_before, "0"));
}

#[test]
fn an_element_shows_the_number_or_is_reported() {
    let outcome = |css: &str, body: &str| {
        let (pdf, info) = render(&document(12, css, body));
        let reported = reported(&info);
        assert!(
            reported
                .iter()
                .all(|(message, _)| message.contains("does not show the number"))
        );
        (text(&pdf, 1), !reported.is_empty())
    };
    for marked in [
        "<b data-fulgur-value=pages><i><u>00</u></i></b>",
        "<b data-fulgur-value=pages><b data-fulgur-value=pages>00</b></b>",
        "<b data-fulgur-value=pages>\n  00\n</b>",
        "<b data-fulgur-value=pages>00<!-- the total --></b>",
        "<b data-fulgur-value=pages>\n</b>",
    ] {
        let shown = outcome("", &format!("<p>of {marked} pages"));
        assert_eq!(shown, ("of12pages".into(), false), "{marked}");
    }
    let item = "<ol><li data-fulgur-value=pages>00</li></ol>";
    assert_eq!(outcome("", item), ("1.12".into(), false));

    // Its text stays, and that is reported.
    for (marked, kept) in [
        ("<b data-fulgur-value=pages>many</b>", "ofmanypages"),
        ("<b data-fulgur-value=pages>0<i>0</i></b>", "of00pages"),
        ("<b data-fulgur-value=pages>0<br>0</b>", "of00pages"),
        ("<b data-fulgur-value=pages><i></i></b>", "ofpages"),
        ("<b data-fulgur-value=pages class=none></b>", "ofpages"),
        (
            "<b data-fulgur-value=pages style='color:transparent'>00</b>",
            "of",
        ),
        (
            "<b data-fulgur-value=pages style='font-size:0'>00</b>",
            "of",
        ),
        (
            "<svg width=50 height=20><text y=15 font-family='Noto Sans' data-fulgur-value=pages>00</text></svg>",
            "of",
        ),
    ] {
        let css = ".none::after { content: none }";
        let (shown, is_reported) = outcome(css, &format!("<p>of {marked} pages"));
        assert!(
            shown.starts_with(kept) && !shown.contains("12"),
            "{marked}: {shown}"
        );
        assert!(is_reported, "{marked}");
    }
    let ellipsis = "p { width: 90px; overflow: hidden; text-overflow: ellipsis;
                    white-space: nowrap }";
    let body = "<p>Total number of <b data-fulgur-value=pages>00</b>";
    assert!(outcome(ellipsis, body).1);
    // The text of one element on two pages.
    let split = "<div style='height:85px'></div>
                 <p style='orphans:1;widows:1' data-fulgur-value=pages>0<br>0<br>0<br>0";
    assert!(outcome("", split).1);
    // The document does not want to show these.
    for style in ["display: none", "visibility: hidden"] {
        let body = format!("<p style='{style}'>of <b data-fulgur-value=pages>00</b></p>y");
        assert!(!outcome("", &body).1, "{style}");
    }
}

#[test]
fn an_underline_is_as_long_as_the_number() {
    let css = "b { display: inline-block; width: 5ch; text-decoration: underline }";
    let marked = "<b data-fulgur-value=pages>0</b>";
    assert_like(112, css, "<p>of TOTAL pages", marked, "<b>112</b>");
}

#[test]
fn a_repeated_element_shows_the_number_on_every_page() {
    // The running element leaves the flow, and its page with it.
    let css = "@page { @top-left { content: element(header) } } .h { position: running(header) }";
    let body = format!("<p class=h>of {MARKED} pages</p>");
    let (pdf, info) = render(&document(13, css, &body));
    for page in [1, 7, 12] {
        assert!(text(&pdf, page).contains("of12pages"), "{page}");
    }
    assert_eq!(reported(&info), []);

    let rows = "<tr><td><div style='height:60px'>r</div>".repeat(12);
    let table = format!("<table><thead><tr><th>of {MARKED} pages</thead>{rows}</table>");
    let (pdf, info) = render(&document(10, "", &table));
    let of = format!("of{}pages", info.page_count);
    assert!(info.page_count > 11);
    assert!(text(&pdf, 1).contains(&of) && text(&pdf, 2).contains(&of));
}

#[test]
fn a_plain_counter_in_the_body_is_reported() {
    let counter = "p::after { content: 'of ' counter(pages) }";
    let warned = |css: &str, body: &str| {
        let (pdf, info) = render(&document(12, css, body));
        let reported = reported(&info);
        assert!(
            reported
                .iter()
                .all(|(message, _)| message.contains("counter(pages) is not"))
        );
        let pages = reported
            .iter()
            .flat_map(|(_, pages)| pages.to_vec())
            .collect::<Vec<_>>();
        (text(&pdf, 1), pages)
    };
    let first = "p.t::after { content: 'of ' counter(pages) }";
    assert_eq!(warned(first, "<p class=t>"), ("of0".into(), vec![1]));
    assert_eq!(warned(counter, "<p>").1, (1..=12).collect::<Vec<_>>());
    // Not shown, or in a place where it is right.
    let hidden = format!("{first} .t {{ display: none }}");
    assert_eq!(warned(&hidden, "<p class=t></p><p>y").1, [0u32; 0]);
    let footer = "@page { @bottom-right { content: counter(page) '/' counter(pages) } }";
    assert_eq!(warned(footer, "<p>").1, [0u32; 0]);
    // A counter of the document itself stays, whatever it counts.
    let own = format!("html {{ counter-reset: pages 66 }} {first}");
    assert_eq!(warned(&own, "<p class=t>"), ("of66".into(), vec![1]));
}

#[test]
fn an_unknown_value_is_reported_and_left_alone() {
    let body = "<p>of <b data-fulgur-value=total>00</b> pages";
    let (pdf, info) = render(&document(12, "", body));
    assert_eq!(text(&pdf, 1), "of00pages");
    let [(message, _)] = reported(&info)[..] else {
        panic!("expected one warning");
    };
    assert!(message.contains("data-fulgur-value=\"total\""));
}

#[test]
fn a_bookmark_with_the_stand_in_is_reported() {
    let body = "<h1>All <b data-fulgur-value=pages>00</b> pages</h1><h1>Other</h1>";
    let (pdf, info) = render(&document(12, "", body));
    assert!(text(&pdf, 1).contains("All12pages"));
    let [(message, pages)] = reported(&info)[..] else {
        panic!("expected one warning");
    };
    assert!(message.contains("All 00 pages"), "{message}");
    assert_eq!(pages, [1]);
    // A label of the document itself does not have the stand-in.
    let (_, info) = render(&document(12, "h1 { bookmark-label: 'Intro' }", body));
    assert_eq!(reported(&info), []);
}

#[test]
fn a_document_without_a_marked_element_stays_the_same() {
    // Digits of the document itself, and an attribute that means nothing.
    let body = "<p>00 88 <b data-value=pages>00</b>";
    let (pdf, info) = render(&document(12, "", body));
    assert_eq!(text(&pdf, 1), "008800");
    assert_eq!(reported(&info), []);
}
