//! `counter(pages)` in the document body.

use super::*;

const FONT: &[u8] = include_bytes!("../../../../examples/.fonts/NotoSans-Regular.ttf");

/// The bundled Noto Sans.
pub(super) fn bundle() -> AssetBundle {
    let mut bundle = AssetBundle::new();
    bundle.add_font_bytes(FONT.to_vec()).unwrap();
    bundle
}

/// A document of `pages` pages with `css`, whose first page shows
/// `<p id=total>`.
fn document(pages: usize, css: &str) -> String {
    let rest = "<p style='break-before:page'>x</p>".repeat(pages - 1);
    format!("{CSS}<style>body {{ font-family: 'Noto Sans' }} {css}</style><p id=total></p>{rest}")
}

/// The PDF of `html`, and whether the total was filled in while drawing.
/// The total must not be in doubt.
fn drawn(html: &str) -> (Vec<u8>, bool) {
    drawn_with(html, &bundle(), false)
}

fn drawn_with(html: &str, bundle: &AssetBundle, bookmarks: bool) -> (Vec<u8>, bool) {
    let renderer = Renderer::new(RenderOptions {
        assets: Some(bundle),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    let config = Config::builder().bookmarks(bookmarks).build();
    let source = Source::Html {
        html,
        base_dir: None,
    };
    with_layout(
        source,
        &config,
        &renderer,
        LayoutConfig::default(),
        bookmarks,
        |laid_out| {
            let filled = laid_out.page_total.is_some();
            assert!(!laid_out.unsettled);
            Ok((draw(laid_out, &config, Default::default(), None)?.0, filled))
        },
    )
    .unwrap()
}

fn text(pdf: &[u8], page: u32) -> String {
    let pdf = lopdf::Document::load_mem(pdf).unwrap();
    pdf.extract_text(&[page]).unwrap().trim().to_owned()
}

#[test]
fn two_digits_are_filled_in_as_if_they_were_text() {
    for pages in [10, 27, 88, 99] {
        let css = |content: &str| format!("#total::after {{ content: {content} }}");
        let (pdf, filled) = drawn(&document(
            pages,
            &css("'Total: ' counter(pages) ' (' counter(pages) ')'"),
        ));
        assert_eq!(filled, pages != 88, "{pages}");
        let (expected, _) = drawn(&document(
            pages,
            &css(&format!("'Total: {pages} ({pages})'")),
        ));
        assert_eq!(text(&pdf, 1), format!("Total: {pages} ({pages})"));
        assert!(pdf == expected, "{pages} pages");
    }
}

#[test]
fn other_totals_and_styles_are_laid_out_again() {
    let after = "#total::after { content: counter(pages) }";
    for (pages, css, expected) in [
        (3, after, "3"),
        (112, after, "112"),
        (
            12,
            "#total::after { content: counter(pages, lower-roman) }",
            "xii",
        ),
        // The placeholder cannot be told from this text.
        (
            12,
            "#total::after { content: '88 of ' counter(pages) }",
            "88 of 12",
        ),
        // The letter splits the digits.
        (
            12,
            "#total::after { content: counter(pages) } #total::first-letter { color: red }",
            "12",
        ),
        (
            12,
            "@media (min-width: 1px) { #total::after { content: counter(pages) } }",
            "12",
        ),
        // Only the zero differs from the default glyphs, if the font has it.
        (
            10,
            "#total::after { content: counter(pages); font-variant-numeric: slashed-zero }",
            "10",
        ),
        (
            12,
            "@page { @top-left { content: string(total) } }
             body { string-set: total counter(pages) }",
            "12",
        ),
    ] {
        let (pdf, filled) = drawn(&document(pages, css));
        assert!(!filled, "{css}");
        let shown = text(&pdf, 1);
        assert_eq!(
            shown.split_whitespace().collect::<String>(),
            expected.replace(' ', ""),
            "{css}"
        );
    }
}

#[test]
fn text_that_looks_like_the_placeholder_is_left_alone() {
    let (pdf, filled) = drawn(&document(
        12,
        "#total::before { content: '88 ' } #total::after { content: counter(pages) }
         #total + p::after { content: ' 88' }",
    ));
    // It is not known to be the document's own, so it is not filled in.
    assert!(!filled);
    assert_eq!(text(&pdf, 1).replace(char::is_whitespace, ""), "8812");
    assert_eq!(text(&pdf, 2).replace(char::is_whitespace, ""), "x88");
}

#[test]
fn counters_the_document_resets_on_its_root_still_count() {
    let (pdf, _) = drawn(&document(
        12,
        "html { counter-reset: section 4 } #total { counter-increment: section }
         #total::after { content: counter(section) '/' counter(pages) }",
    ));
    assert_eq!(text(&pdf, 1), "5/12");
}

#[test]
fn a_running_header_shows_the_total() {
    // The header leaves the flow, and its page with it.
    let (pdf, filled) = drawn(&document(
        13,
        "@page { @top-left { content: element(header) } }
         #total { position: running(header) } #total::after { content: 'of ' counter(pages) }",
    ));
    assert!(filled);
    for page in [1, 12] {
        assert!(text(&pdf, page).contains("of 12"), "{page}");
    }
}

#[test]
fn margin_boxes_keep_their_total() {
    let (pdf, filled) = drawn(&document(
        12,
        "@page { @top-left { content: counter(page) '/' counter(pages) } }",
    ));
    assert!(!filled);
    assert!(text(&pdf, 2).contains("2/12"));
}

#[test]
fn a_total_that_changes_the_number_of_pages_ends() {
    // With fewer than 10 pages the total fits on the page and with 10 it
    // does not, so no total is right.
    let html = format!(
        "{CSS}<style>body {{ font: 100px 'Noto Sans' }} div {{ height: 160px }}
         #total::after {{ content: counter(pages); display: block; line-height: 160px;
         width: 100px; word-break: break-all }}</style><div id=total></div>{}",
        "<div></div>".repeat(8)
    );
    let bundle = bundle();
    let output = Renderer::new(RenderOptions {
        assets: Some(&bundle),
        ..Default::default()
    })
    .unwrap()
    .render_html_with_info(&html, None, &Config::default(), InfoOptions::new())
    .unwrap();
    assert!(!output.pdf.is_empty());
}

#[test]
fn a_document_that_hides_the_counter_still_shows_the_total() {
    let after = "#total::after { content: 'of ' counter(pages) }";
    for css in [
        "html { counter-set: chapter 1 }",
        "* { counter-set: none }",
        "html { all: initial }",
        "html { display: contents }",
        "#total::after { counter-set: x 1 }",
        "html { counter-set: x 1 } #total { counter-set: x 1 }",
    ] {
        for pages in [3, 12] {
            let (pdf, _) = drawn(&document(pages, &format!("{css} {after}")));
            assert!(text(&pdf, 1).contains(&format!("of {pages}")), "{css}");
        }
    }
    let (pdf, _) = drawn(&document(
        13,
        "@page { @top-left { content: element(header) } }
         #total { position: running(header); counter-set: x 1 }
         #total::after { content: 'of ' counter(pages) }",
    ));
    assert!(text(&pdf, 5).contains("of 12"));
}

/// The PDF of `html`, and whether it comes with a warning about the total.
fn with_warning(html: &str) -> (Vec<u8>, bool) {
    let bundle = bundle();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&bundle),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    let options = fulgur_core::info::InfoOptions::new();
    let output = renderer
        .render_html_with_info(html, None, &Config::default(), options)
        .unwrap();
    let warned = output
        .info
        .warnings
        .iter()
        .any(|warning| warning.kind == fulgur_core::info::WarningKind::PageTotalUnsettled);
    (output.pdf, warned)
}

#[test]
fn a_counter_of_the_document_named_pages_is_left_alone() {
    let after = "#total::after { content: counter(pages) }";
    for (css, expected) in [
        ("body { counter-increment: pages 7 }", "7"),
        ("html { counter-reset: pages 66 }", "66"),
        ("html { counter-set: pages 5 }", "5"),
        ("body { counter-reset: pages 88 }", "88"),
        ("html { counter-reset: pages }", "0"),
        ("html { counter-reset: pages 12 }", "12"),
        (
            "body { counter-reset: pages 11; counter-increment: pages }",
            "12",
        ),
    ] {
        let (pdf, warned) = with_warning(&document(12, &format!("{css} {after}")));
        assert_eq!(text(&pdf, 1), expected, "{css}");
        assert!(warned, "{css}");
    }
}

#[test]
fn full_width_digits_are_not_taken_for_other_text() {
    let mut bundle = bundle();
    bundle
        .add_font_bytes(
            include_bytes!("../../../../examples/.fonts/NotoSansJP-Regular.otf").to_vec(),
        )
        .unwrap();
    let html = |content: &str| {
        document(
            12,
            &format!(
                "body {{ font-family: 'Noto Sans', 'Noto Sans JP' }}
                 #total::after {{ content: {content}; text-transform: full-width }}"
            ),
        )
    };
    let (pdf, filled) = drawn_with(&html("counter(pages)"), &bundle, false);
    assert!(!filled);
    assert!(pdf == drawn_with(&html("'12'"), &bundle, false).0);
}

#[test]
fn a_bookmark_label_shows_the_total() {
    for (pages, css, attribute) in [
        (3, "h1 { bookmark-label: 'n ' counter(pages) }", ""),
        (12, "h1 { bookmark-label: 'n ' counter(pages) }", ""),
        (12, "", "style=\"bookmark-label: 'n ' counter(pages)\""),
    ] {
        let html = document(pages, css).replace("<p id=total>", &format!("<h1 {attribute}>T</h1>"));
        let (pdf, _) = drawn_with(&html, &bundle(), true);
        let title = format!("n {pages}");
        let pdf = lopdf::Document::load_mem(&pdf).unwrap();
        let shown = pdf.objects.values().any(|object| {
            object
                .as_dict()
                .and_then(|dictionary| dictionary.get(b"Title"))
                .and_then(lopdf::decode_text_string)
                .is_ok_and(|found| found == title)
        });
        assert!(shown, "{css} {attribute}: {title}");
    }
}

#[test]
fn a_total_in_the_margin_boxes_alone_needs_one_layout() {
    // The placeholder is only filled in or laid out again for the body.
    let footer = "@page { @bottom-right { content: counter(page) '/' counter(pages) } }
                  /* counter(pages) */ .pages { page: pages }
                  @media (max-width: 600px) { p { color: red } }";
    let html = document(3, footer);
    let bundle = bundle();
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&bundle),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    let source = Source::Html {
        html: &html,
        base_dir: None,
    };
    let config = Config::default();
    let resources = |shared: &SharedResources<'_>, _: &url::Url| {
        let resources = shared.with_stylesheets(&[]);
        let document = parse_html_with_resources(html.as_bytes(), &resources).unwrap();
        let usage = page_total::Usage::of(&document, &[], true, page_total::Attempt::first());
        assert!(usage.is_nowhere());
        Ok(())
    };
    with_resources(source, &config, &renderer, resources).unwrap();
}

#[test]
fn kerning_around_the_total_is_that_of_its_own_digits() {
    for pages in [11, 14, 17, 47, 74] {
        let html = |total: &str| {
            document(
                pages,
                &format!(
                    "#total {{ text-align: right }} #total::after {{ content: '7' {total} '.' }}"
                ),
            )
        };
        let (pdf, _) = drawn(&html("counter(pages)"));
        assert!(pdf == drawn(&html(&format!("'{pages}'"))).0, "{pages}");
    }
}

#[test]
fn a_total_that_is_not_plain_is_laid_out_again() {
    let mut bundle = bundle();
    bundle
        .add_font_bytes(
            include_bytes!("../../../../examples/.fonts/NotoSansJP-Regular.otf").to_vec(),
        )
        .unwrap();
    let after = "#total::after { content: counter(pages) ' of' }";
    let header = "@page { @top-left { content: element(header) } }";
    for (pages, css) in [
        // Layout has another viewport than the cascade that is read.
        (
            13,
            format!(
                "{header} {after} @media (min-width: 1px) {{ #total {{ position: running(header) }} }}"
            ),
        ),
        (
            12,
            format!("{after} @media (min-width: 1px) {{ html {{ counter-set: c 1 }} }}"),
        ),
        (
            10,
            format!("{after} #total::first-line {{ font-variant-numeric: slashed-zero }}"),
        ),
    ] {
        let (pdf, filled) = drawn_with(&document(pages, &css), &bundle, false);
        assert!(!filled, "{css}");
        let total = lopdf::Document::load_mem(&pdf).unwrap().get_pages().len();
        assert!(text(&pdf, 1).contains(&format!("{total} of")), "{css}");
    }
    let full_width = |total: &str| {
        document(
            12,
            &format!(
                "body {{ font-family: 'Noto Sans', 'Noto Sans JP' }}
                 #total::first-line {{ text-transform: full-width }}
                 #total::after {{ content: {total} }}"
            ),
        )
    };
    let (pdf, _) = drawn_with(&full_width("counter(pages)"), &bundle, false);
    assert!(pdf == drawn_with(&full_width("'12'"), &bundle, false).0);
}

#[test]
fn a_marker_shows_the_total_its_list_has() {
    let html = |total: &str| {
        document(
            12,
            &format!(
                "html {{ counter-set: c 1 }} li {{ counter-set: x 1 }}
                 li::marker {{ content: {total} ' ' }}"
            ),
        )
        .replace("<p id=total></p>", "<ul><li>a</ul>")
    };
    let (pdf, _) = drawn(&html("counter(pages)"));
    assert!(pdf == drawn(&html("'12'")).0);
}

#[test]
fn a_label_from_an_imported_stylesheet_shows_the_total() {
    let mut bundle = bundle();
    bundle.add_css("@import 'labels.css';");
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("labels.css"),
        "h1 { bookmark-label: 'n ' counter(pages) }",
    )
    .unwrap();
    let html = document(12, "").replace("<p id=total>", "<h1>T</h1>");
    let renderer = Renderer::new(RenderOptions {
        assets: Some(&bundle),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap();
    let info = renderer
        .render_html_with_info(
            &html,
            Some(dir.path()),
            &Config::default(),
            fulgur_core::info::InfoOptions::new(),
        )
        .unwrap()
        .info;
    assert_eq!(info.headings[0].text, "n 12");
}

#[test]
fn a_total_that_the_document_hides_is_a_warning() {
    let warns = |css: &str, rest: &str| with_warning(&format!("{}{rest}", document(12, css))).1;
    let after = "#total::after { content: counter(pages) }";
    assert!(warns(
        &format!(".x {{ counter-increment: pages }} {after}"),
        "<i class=x></i>"
    ));
    assert!(warns(
        "* { counter-set: none } h1 { bookmark-label: 'n ' counter(pages) }",
        "<h1>T</h1>"
    ));
    assert!(!warns(after, ""));
    // Layout applies one of these queries, the cascade that is read the other.
    for query in ["(max-width: 600px)", "(min-width: 700px)"] {
        assert!(warns(
            &format!("@media {query} {{ body {{ counter-reset: pages }} }} {after}"),
            ""
        ));
    }
    // A counter that is not shown is not in doubt.
    assert!(!warns("body { counter-reset: pages }", ""));
}

#[test]
fn a_total_from_a_style_attribute_is_shown() {
    let (pdf, _) = drawn(&format!(
        "{}<p style=\"--l: 'of ' counter(pages)\"></p>",
        document(
            12,
            "@media (min-width: 700px) { p::after { content: var(--l) } }"
        )
    ));
    let last = (1..=12).map(|page| text(&pdf, page)).collect::<String>();
    assert!(last.contains("of 12"), "{last}");
    let bundle = bundle();
    let info = Renderer::new(RenderOptions {
        assets: Some(&bundle),
        system_fonts: false,
        ..Default::default()
    })
    .unwrap()
    .render_html_with_info(
        &format!(
            "{}<h1 style=\"--l: 'n ' counter(pages)\">T</h1>",
            document(12, "h1 { bookmark-label: var(--l) }")
        ),
        None,
        &Config::default(),
        fulgur_core::info::InfoOptions::new(),
    )
    .unwrap()
    .info;
    assert_eq!(info.headings[0].text, "n 12");
}
