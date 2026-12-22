use super::*;
use fulgur_core::info::{self, WarningKind};

const PAGE: &str = "<style>
    @page { size: 400px 200px; margin: 20px 40px }
    body, h1, h2, p { margin: 0; font: 10px/20px 'Noto Sans' }</style>";

fn rendered(html: &str, options: InfoOptions) -> RenderOutput {
    rendered_with(html, options, None)
}

fn rendered_with(html: &str, options: InfoOptions, base_dir: Option<&Path>) -> RenderOutput {
    let mut bundle = AssetBundle::new();
    bundle
        .add_font_bytes(include_bytes!("../../../../examples/.fonts/NotoSans-Regular.ttf").to_vec())
        .unwrap();
    Renderer::new(RenderOptions {
        assets: Some(&bundle),
        system_fonts: base_dir.is_some(),
        ..Default::default()
    })
    .unwrap()
    .render_html_with_info(html, base_dir, &Config::default(), options)
    .unwrap()
}

fn info(html: &str) -> RenderInfo {
    rendered(html, InfoOptions::new()).info
}

#[test]
fn pages_have_their_size_and_margins() {
    let info = info(&format!(
        "{PAGE}<style>@page wide {{ size: 800px 400px }} #b {{ page: wide }}</style>
         <p>one</p><p id=b>two</p>"
    ));
    assert_eq!(info.page_count, 2);
    let (first, second) = (&info.pages[0], &info.pages[1]);
    assert_eq!((first.number, first.width, first.height), (1, 300.0, 150.0));
    assert_eq!((first.margin.top, first.margin.left), (15.0, 30.0));
    assert_eq!((second.number, second.width), (2, 600.0));
    assert_eq!(second.name.as_deref(), Some("wide"));
}

#[test]
fn elements_have_their_position_on_every_page() {
    let info = info(&format!(
        "{PAGE}<p id=first>one</p><div id=long style='height:200px'></div>
         <p id=hidden style='display:none'>no</p><p id=first>again</p>
         <p style='break-before:page'><span id=inline>in</span></p>"
    ));
    let ids: Vec<_> = info.elements.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["first", "long", "inline"]);
    let first = &info.elements[0];
    assert_eq!((first.page, first.x, first.y), (1, 30.0, 15.0));
    assert_eq!(first.areas.len(), 1);
    assert_eq!((first.areas[0].width, first.areas[0].height), (240.0, 15.0));
    let long = &info.elements[1];
    let pages: Vec<_> = long.areas.iter().map(|area| area.page).collect();
    assert_eq!((long.page, pages), (1, vec![1, 2]));
    let height: f32 = long.areas.iter().map(|area| area.height).sum();
    assert!((height - 150.0).abs() < 0.01, "{height}");
    assert_eq!(info.elements[2].page, 3);
}

#[test]
fn a_moved_element_is_where_it_is_drawn() {
    let info = info(&format!(
        "{PAGE}<div id=a style='width:40px;height:20px;transform:translate(40px,20px) rotate(90deg)'>
         </div>"
    ));
    let area = info.elements[0].areas[0];
    for (value, expected) in [
        (area.x, 67.5),
        (area.y, 22.5),
        (area.width, 15.0),
        (area.height, 30.0),
    ] {
        assert!((value - expected).abs() < 0.01, "{area:?}");
    }
}

#[test]
fn an_image_with_an_id_has_its_area() {
    let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'/%3E";
    let info = info(&format!(
        "{PAGE}<img id=logo style=\"width:40px;height:20px;display:block\" src=\"{svg}\">"
    ));
    let areas: Vec<_> = info.elements[0]
        .areas
        .iter()
        .map(|area| (area.x, area.y, area.width, area.height))
        .collect();
    assert_eq!(areas, [(30.0, 15.0, 30.0, 15.0)]);
}

#[test]
fn a_turned_page_says_so() {
    let info = info(&format!(
        "{PAGE}<style>@page {{ page-orientation: rotate-left }}</style><p>x</p>"
    ));
    assert_eq!((info.pages[0].rotation, info.pages[0].width), (270, 300.0));
}

#[test]
fn headings_do_not_need_bookmarks() {
    let output = rendered(
        &format!(
            "{PAGE}<h1 id=top>First  one</h1><h2 style='break-before:page'>Second</h2>
             <h2 style='bookmark-level:none'>Left out</h2>"
        ),
        InfoOptions::new(),
    );
    let headings: Vec<_> = output
        .info
        .headings
        .iter()
        .map(|h| (h.level, h.text.as_str(), h.id.as_deref(), h.page))
        .collect();
    assert_eq!(
        headings,
        [(1, "First one", Some("top"), 1), (2, "Second", None, 2)]
    );
    let pdf = lopdf::Document::load_mem(&output.pdf).unwrap();
    assert!(!pdf.catalog().unwrap().has(b"Outlines"));
}

#[test]
fn links_have_their_target_and_areas() {
    let info = info(&format!(
        "{PAGE}<style>@page {{ @top-left {{ content: element(h) }} }} #h {{ position: running(h) }}
         </style><div id=h><a href='https://example.org/h'>head</a></div>
         <p><a href='https://example.org/a'>out</a> <a href='#b'>in</a> <a href='#none'>gone</a></p>
         <p id=b style='break-before:page'>b</p>"
    ));
    let links: Vec<_> = info
        .links
        .iter()
        .map(|link| (link.href.as_str(), link.target_page, link.areas[0].page))
        .collect();
    assert_eq!(
        links,
        [
            ("https://example.org/a", None, 1),
            ("#b", Some(2), 1),
            ("#none", None, 1),
            ("https://example.org/h", None, 1),
            ("https://example.org/h", None, 2),
        ]
    );
    let missing: Vec<_> = info
        .warnings
        .iter()
        .filter(|w| w.kind == WarningKind::LinkTargetMissing)
        .map(|w| (w.url.as_deref(), w.pages.as_slice()))
        .collect();
    assert_eq!(missing, [(Some("#none"), &[1][..])]);
    let area = info.links[0].areas[0];
    assert_eq!(area.x, 30.0);
    assert!(area.y >= 15.0 && area.y + area.height <= 30.0, "{area:?}");
}

#[test]
fn problems_are_warnings() {
    // Bundled fonts alone refuse text they have no glyph for.
    let html = format!(
        "{PAGE}<p>fine</p><p style='break-before:page'>a \u{10FFF0} b \u{10FFF0}</p>
         <img src='gone.png'><img src='bad.png'>
         <div style='height:9px;background:url(back.png)'></div>"
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("bad.png"), "no image").unwrap();
    let info = rendered_with(&html, InfoOptions::new(), Some(dir.path())).info;
    let missing: Vec<_> = info
        .warnings
        .iter()
        .filter(|w| w.kind == WarningKind::MissingCharacter)
        .collect();
    assert_eq!(missing.len(), 1, "{:?}", info.warnings);
    assert_eq!(missing[0].pages, [2]);
    assert!(missing[0].message.contains("U+10FFF0"));
    for name in ["gone.png", "bad.png", "back.png"] {
        assert!(
            info.warnings.iter().any(|w| {
                w.kind == WarningKind::ImageNotLoaded
                    && w.url.as_ref().is_some_and(|url| url.ends_with(name))
            }),
            "{name}: {:?}",
            info.warnings
        );
    }
    assert!(info.warnings.iter().all(|w| !w.message.is_empty()));
}

#[test]
fn a_data_url_is_reported_without_its_data() {
    let info = info(&format!(
        "{PAGE}<img src='data:image/png;base64,bm8gaW1hZ2U='>"
    ));
    let urls: Vec<_> = info
        .warnings
        .iter()
        .filter_map(|w| w.url.as_deref())
        .collect();
    assert_eq!(urls, ["data:image/png;base64,…"], "{:?}", info.warnings);
}

#[test]
fn a_clean_document_has_no_warnings() {
    let info = info(&format!(
        "<!DOCTYPE html><html><head>{PAGE}</head><body><p>fine</p></body></html>"
    ));
    assert_eq!(info.warnings, []);
}

#[test]
fn asking_for_information_does_not_change_the_pdf() {
    let html = format!("{PAGE}<h1 id=a>A</h1><a href='#a'>a</a>");
    let output = rendered(&html, InfoOptions::new());
    let mut bundle = AssetBundle::new();
    bundle
        .add_font_bytes(include_bytes!("../../../../examples/.fonts/NotoSans-Regular.ttf").to_vec())
        .unwrap();
    let options = RenderOptions {
        assets: Some(&bundle),
        system_fonts: false,
        ..Default::default()
    };
    let plain = render_html_with_options(&html, None, &Config::default(), &options).unwrap();
    assert!(output.pdf == plain);
    assert_eq!(info::read_embedded(&output.pdf).unwrap(), None);
}

#[test]
fn embedded_information_can_be_read_and_removed() {
    let html = format!("{PAGE}<h1 id=secret-name>A heading</h1>");
    let output = rendered(&html, InfoOptions::new().embed(true));
    assert_eq!(
        info::read_embedded(&output.pdf).unwrap().as_ref(),
        Some(&output.info)
    );
    let pages = lopdf::Document::load_mem(&output.pdf).unwrap().get_pages();

    let clean = info::remove_embedded(&output.pdf).unwrap().unwrap();
    assert_eq!(info::read_embedded(&clean).unwrap(), None);
    let pdf = lopdf::Document::load_mem(&clean).unwrap();
    assert_eq!(pdf.get_pages().len(), pages.len());
    assert_eq!(pdf.extract_text(&[1]).unwrap().trim(), "A heading");
    for object in pdf.objects.values() {
        let dict = match object {
            lopdf::Object::Stream(stream) => {
                let content = stream.get_plain_content().unwrap_or_default();
                assert!(!content.windows(11).any(|bytes| bytes == b"secret-name"));
                &stream.dict
            }
            lopdf::Object::Dictionary(dict) => dict,
            _ => continue,
        };
        assert!(!dict.has(b"EF") && !dict.has(b"EmbeddedFiles"), "{dict:?}");
    }
}
